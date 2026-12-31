//! Skills and agent templates. Reads the Claude Code format (SKILL.md with YAML
//! frontmatter, agents/*.md) from ~/.claude, plugins, the project, and ~/.cognix.

use crate::config::home;
use serde::Serialize;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Serialize)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub path: String,
    pub dir: String,
    /// "cognix" | "claude" | "plugin" | "project"
    pub source: String,
}

impl Skill {
    pub fn body(&self) -> String {
        std::fs::read_to_string(&self.path).unwrap_or_default()
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct AgentTemplate {
    pub name: String,
    pub description: String,
    pub model: Option<String>,
    pub tools: Option<Vec<String>>,
    pub system: String,
    pub source: String,
    pub path: String,
}

/// Minimal YAML frontmatter reader: top-level `key: value` pairs, including
/// folded (`>`/`|`) and indented continuation values.
pub fn frontmatter(text: &str) -> (Vec<(String, String)>, String) {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return (vec![], text.to_string());
    }
    let mut pairs: Vec<(String, String)> = vec![];
    let mut consumed = 1;
    for line in lines.by_ref() {
        consumed += 1;
        if line.trim() == "---" {
            break;
        }
        let indented = line.starts_with(' ') || line.starts_with('\t');
        if !indented {
            if let Some((k, v)) = line.split_once(':') {
                let v = v.trim();
                let v = if matches!(v, ">" | "|" | ">-" | "|-") { "" } else { v };
                pairs.push((k.trim().to_string(), unquote(v)));
                continue;
            }
        }
        if let Some(last) = pairs.last_mut() {
            if !last.1.is_empty() {
                last.1.push(' ');
            }
            last.1.push_str(line.trim().trim_start_matches("- "));
        }
    }
    let body: String = text.lines().skip(consumed).collect::<Vec<_>>().join("\n");
    (pairs, body)
}

fn unquote(s: &str) -> String {
    s.trim_matches('"').trim_matches('\'').to_string()
}

fn get(pairs: &[(String, String)], k: &str) -> Option<String> {
    pairs.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone()).filter(|v| !v.is_empty())
}

fn find_files(root: &Path, file_name: Option<&str>, parent_name: Option<&str>, max_depth: usize) -> Vec<PathBuf> {
    if !root.exists() {
        return vec![];
    }
    ignore::WalkBuilder::new(root)
        .max_depth(Some(max_depth))
        .hidden(false)
        .git_ignore(false)
        .follow_links(true)
        .build()
        .filter_map(Result::ok)
        .map(|e| e.into_path())
        .filter(|p| p.is_file())
        .filter(|p| file_name.map_or(true, |f| p.file_name().and_then(|n| n.to_str()) == Some(f)))
        .filter(|p| {
            parent_name.map_or(true, |d| {
                p.parent().and_then(|x| x.file_name()).and_then(|n| n.to_str()) == Some(d)
                    && p.extension().and_then(|e| e.to_str()) == Some("md")
            })
        })
        .collect()
}

pub fn cognix_skills_dir() -> PathBuf {
    home().join("skills")
}

pub fn load_skills(workspace: Option<&Path>) -> Vec<Skill> {
    let claude = dirs::home_dir().unwrap_or_default().join(".claude");
    let mut roots: Vec<(PathBuf, &str, usize)> = vec![];
    // When the workspace is the home folder, its .claude/ is the global one, not a project's.
    if let Some(ws) = workspace.filter(|w| Some(w.to_path_buf()) != dirs::home_dir()) {
        roots.push((ws.join(".cognix/skills"), "project", 3));
        roots.push((ws.join(".claude/skills"), "project", 3));
    }
    roots.push((cognix_skills_dir(), "cognix", 3));
    roots.push((claude.join("skills"), "claude", 3));
    roots.push((claude.join("plugins"), "plugin", 8));

    let mut seen = HashSet::new();
    let mut out = vec![];
    for (root, source, depth) in roots {
        for path in find_files(&root, Some("SKILL.md"), None, depth) {
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            let (fm, _) = frontmatter(&text);
            let dir = path.parent().unwrap_or(&root).to_path_buf();
            let name = get(&fm, "name")
                .unwrap_or_else(|| dir.file_name().unwrap_or_default().to_string_lossy().to_string());
            // Earlier roots win, so project skills override global ones.
            if !seen.insert(name.clone()) {
                continue;
            }
            out.push(Skill {
                name,
                description: get(&fm, "description").unwrap_or_default(),
                path: path.to_string_lossy().into(),
                dir: dir.to_string_lossy().into(),
                source: source.into(),
            });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

pub fn load_agent_templates(workspace: Option<&Path>) -> Vec<AgentTemplate> {
    let claude = dirs::home_dir().unwrap_or_default().join(".claude");
    let mut roots: Vec<(PathBuf, &str, usize)> = vec![];
    // When the workspace is the home folder, its .claude/ is the global one, not a project's.
    if let Some(ws) = workspace.filter(|w| Some(w.to_path_buf()) != dirs::home_dir()) {
        roots.push((ws.join(".cognix/agents"), "project", 1));
        roots.push((ws.join(".claude/agents"), "project", 1));
    }
    roots.push((home().join("agents"), "cognix", 1));
    roots.push((claude.join("agents"), "claude", 1));
    roots.push((claude.join("plugins"), "plugin", 8));

    let mut seen = HashSet::new();
    let mut out = vec![];
    for (root, source, depth) in roots {
        let files = if source == "plugin" {
            find_files(&root, None, Some("agents"), depth)
        } else {
            find_files(&root, None, None, depth)
                .into_iter()
                .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("md"))
                .collect()
        };
        for path in files {
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            let (fm, body) = frontmatter(&text);
            let Some(name) = get(&fm, "name") else { continue };
            if !seen.insert(name.clone()) {
                continue;
            }
            out.push(AgentTemplate {
                name,
                description: get(&fm, "description").unwrap_or_default(),
                model: get(&fm, "model"),
                tools: get(&fm, "tools").map(|t| t.split(',').map(|s| s.trim().to_string()).collect()),
                system: body.trim().to_string(),
                source: source.into(),
                path: path.to_string_lossy().into(),
            });
        }
    }
    out
}

fn tokens(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() > 2)
        .map(String::from)
        .collect()
}

/// Cheap lexical relevance so hundreds of installed skills don't flood a small model's context.
pub fn rank<'a, T>(items: &'a [T], query: &str, k: usize, text: impl Fn(&T) -> (String, String)) -> Vec<&'a T> {
    let q: HashSet<String> = tokens(query).into_iter().collect();
    if q.is_empty() {
        return vec![];
    }
    let mut scored: Vec<(f32, &T)> = items
        .iter()
        .map(|it| {
            let (name, desc) = text(it);
            let name_t = tokens(&name.replace('-', " "));
            let desc_t = tokens(&desc);
            let mut s = 0.0;
            for t in &q {
                if name_t.iter().any(|n| n == t) {
                    s += 3.0;
                }
                s += desc_t.iter().filter(|d| *d == t).count().min(3) as f32;
            }
            (s / (1.0 + (desc_t.len() as f32).ln().max(1.0) * 0.2), it)
        })
        .filter(|(s, _)| *s > 0.9)
        .collect();
    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
    scored.into_iter().take(k).map(|(_, it)| it).collect()
}

pub fn slug(s: &str) -> String {
    let s: String = s
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect();
    s.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-")
}

pub fn create_skill(dir: &Path, name: &str, description: &str, instructions: &str) -> anyhow::Result<PathBuf> {
    let d = dir.join(slug(name));
    std::fs::create_dir_all(&d)?;
    let p = d.join("SKILL.md");
    let desc = description.replace('\n', " ");
    std::fs::write(&p, format!("---\nname: {}\ndescription: {}\n---\n\n{}\n", slug(name), desc, instructions.trim()))?;
    Ok(p)
}

// ───────────────────────────── cache ─────────────────────────────
// Scanning ~/.claude (plugins included) takes about a second with hundreds of skills. Serve the last
// scan instantly and refresh it in the background when it's older than the TTL.

type Loaded = (Arc<Vec<Skill>>, Arc<Vec<AgentTemplate>>);
struct Cache {
    at: Instant,
    workspace: Option<PathBuf>,
    data: Loaded,
    refreshing: bool,
}
static CACHE: Mutex<Option<Cache>> = Mutex::new(None);
const TTL: Duration = Duration::from_secs(90);

fn scan(workspace: Option<&Path>) -> Loaded {
    (Arc::new(load_skills(workspace)), Arc::new(load_agent_templates(workspace)))
}

/// Skills and agent templates for a workspace, from cache when possible.
pub fn cached(workspace: Option<&Path>) -> Loaded {
    let ws = workspace.map(Path::to_path_buf);
    {
        let mut g = CACHE.lock().unwrap();
        if let Some(c) = g.as_mut().filter(|c| c.workspace == ws) {
            if c.at.elapsed() > TTL && !c.refreshing {
                c.refreshing = true;
                let ws2 = ws.clone();
                std::thread::spawn(move || {
                    let data = scan(ws2.as_deref());
                    *CACHE.lock().unwrap() = Some(Cache { at: Instant::now(), workspace: ws2, data, refreshing: false });
                });
            }
            return c.data.clone();
        }
    }
    let data = scan(workspace);
    *CACHE.lock().unwrap() = Some(Cache { at: Instant::now(), workspace: ws, data: data.clone(), refreshing: false });
    data
}

/// Forget the cache after skills are created or deleted.
pub fn invalidate() {
    *CACHE.lock().unwrap() = None;
}
