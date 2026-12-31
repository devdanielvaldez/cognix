//! Remote watch: per-project monitoring of the upstream branch. Fetches on an interval, documents
//! incoming commits (AI summary + commit list) and pulls when it's safe to.

use crate::config::{home, Config};
use crate::events::{Emitter, Event};
use crate::git;
use crate::ollama::{Message, Ollama};
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct WatchCfg {
    pub enabled: bool,
    pub interval_min: u64,
    pub auto_pull: bool,
    /// ff (fast-forward only) | rebase (rebase local commits on top, with autostash)
    pub pull_mode: String,
    pub document: bool,
    /// Markdown file inside the repository (kept out of git via .git/info/exclude). Empty = app only.
    pub doc_file: String,
}

impl Default for WatchCfg {
    fn default() -> Self {
        Self { enabled: false, interval_min: 10, auto_pull: true, pull_mode: "ff".into(), document: true, doc_file: ".cognix/UPDATES.md".into() }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct IncomingCommit {
    pub short: String,
    pub author: String,
    pub when: String,
    pub subject: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Update {
    pub id: String,
    pub at: String,
    pub branch: String,
    pub upstream: String,
    /// HEAD before and the upstream commit that arrived.
    pub from: String,
    pub to: String,
    pub commits: Vec<IncomingCommit>,
    pub stat: String,
    pub summary: String,
    pub pulled: bool,
    pub note: String,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Project {
    pub root: String,
    pub name: String,
    pub cfg: WatchCfg,
    pub last_check: Option<String>,
    pub last_error: Option<String>,
    pub incoming: u32,
    pub updates: usize,
}

fn cfg_path() -> PathBuf {
    home().join("watch.json")
}

pub fn load_all() -> HashMap<String, WatchCfg> {
    std::fs::read_to_string(cfg_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn save_cfg(root: &str, cfg: &WatchCfg) -> Result<()> {
    let mut all = load_all();
    all.insert(root.to_string(), cfg.clone());
    std::fs::write(cfg_path(), serde_json::to_string_pretty(&all)?)?;
    Ok(())
}

fn updates_path(root: &str) -> PathBuf {
    let name = Path::new(root).file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "project".into());
    let hash = format!("{:x}", root.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3)));
    let dir = home().join("updates");
    let _ = std::fs::create_dir_all(&dir);
    dir.join(format!("{name}-{}.json", &hash[..8]))
}

pub fn load_updates(root: &str) -> Vec<Update> {
    std::fs::read_to_string(updates_path(root)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Delete a project's update history.
pub fn clear_updates(root: &str) {
    let _ = std::fs::remove_file(updates_path(root));
}

fn save_updates(root: &str, list: &[Update]) -> Result<()> {
    let keep = &list[list.len().saturating_sub(200)..];
    std::fs::write(updates_path(root), serde_json::to_string_pretty(keep)?)?;
    Ok(())
}

/// Make sure a path inside the repo is ignored locally without touching the tracked .gitignore.
fn exclude_locally(root: &Path, rel: &str) {
    let first = rel.split('/').next().unwrap_or(rel);
    let pattern = if rel.contains('/') { format!("/{first}/") } else { format!("/{first}") };
    let p = root.join(".git/info/exclude");
    let text = std::fs::read_to_string(&p).unwrap_or_default();
    if !text.lines().any(|l| l.trim() == pattern) {
        let _ = std::fs::create_dir_all(root.join(".git/info"));
        let _ = std::fs::write(&p, format!("{text}{}{pattern}\n", if text.is_empty() || text.ends_with('\n') { "" } else { "\n" }));
    }
}

fn to_markdown(u: &Update) -> String {
    let mut s = format!(
        "## {} · {} new commit{} on `{}`\n\n`{}` → `{}` · {}\n\n",
        chrono::DateTime::parse_from_rfc3339(&u.at).map(|d| d.format("%Y-%m-%d %H:%M").to_string()).unwrap_or_else(|_| u.at.clone()),
        u.commits.len(),
        if u.commits.len() == 1 { "" } else { "s" },
        u.upstream,
        u.from,
        u.to,
        if u.pulled { "pulled".to_string() } else { format!("not pulled — {}", u.note) },
    );
    if !u.summary.trim().is_empty() {
        s.push_str(u.summary.trim());
        s.push_str("\n\n");
    }
    s.push_str("<details><summary>Commits</summary>\n\n");
    for c in &u.commits {
        s.push_str(&format!("- `{}` {} — {} ({})\n", c.short, c.subject, c.author, c.when));
    }
    s.push_str(&format!("\n```\n{}\n```\n</details>\n\n", u.stat.trim()));
    s
}

fn write_doc(root: &Path, rel: &str, u: &Update) -> Result<()> {
    let p = root.join(rel);
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    exclude_locally(root, rel);
    let header = "# Incoming updates\n\nRemote changes documented by Cognix before pulling them. Newest first.\n\n";
    let old = std::fs::read_to_string(&p).unwrap_or_default();
    let rest = old.strip_prefix(header).unwrap_or(&old);
    std::fs::write(&p, format!("{header}{}{rest}", to_markdown(u)))?;
    Ok(())
}

async fn summarize(ollama: &Ollama, config: &Config, commits: &str, stat: &str, patch: &str) -> Result<String> {
    let v = ollama
        .chat_json(
            &config.model_for("fast"),
            &[
                Message::system(
                    "You brief a developer on changes that teammates pushed to the remote branch, before they pull them. \
                     Write Markdown with: '### Summary' (2-4 bullets of what changed and why), '### Notable changes' (key files or features), \
                     and '### Heads-up' only if the diff shows something to act on (new dependencies, migrations, config or env changes, breaking APIs, removed files). \
                     Be concrete and brief. Describe only what the commits and diff show. Write in English.",
                ),
                Message::user(format!("Commits:\n{commits}\n\nFiles changed:\n{stat}\n\nDiff (may be truncated):\n{patch}")),
            ],
            json!({ "type": "object", "properties": { "markdown": { "type": "string" } }, "required": ["markdown"] }),
            json!({ "temperature": 0.2, "num_ctx": config.num_ctx }),
        )
        .await?;
    Ok(v["markdown"].as_str().unwrap_or("").to_string())
}

pub struct Check<'a> {
    pub root: &'a Path,
    pub cfg: &'a WatchCfg,
    pub config: &'a Config,
    pub emit: &'a Emitter,
    /// The agent is working in this project right now: document, but don't pull under it.
    pub agent_busy: bool,
    /// Pull even if auto_pull is off (the user pressed "Pull now").
    pub force_pull: bool,
}

fn event(emit: &Emitter, root: &Path, kind: &str, count: u32, detail: String) {
    emit(Event::GitWatch {
        root: root.to_string_lossy().into(),
        project: root.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
        kind: kind.into(),
        count,
        detail,
    });
}

impl Check<'_> {
    /// Fetch, document anything new, and pull when safe. Returns the update that was recorded, if any.
    pub async fn run(&self) -> Result<Option<Update>> {
        let ws = self.root;
        let st = git::status(ws).await?;
        if !st.repo {
            bail!("Not a git repository");
        }
        let Some(upstream) = st.upstream.clone() else { bail!("Branch '{}' has no upstream; push it once first", st.branch) };
        git::exec(ws, "git", &["fetch", "--prune", "--quiet"], 120).await?.check()?;
        let behind: u32 = git::git(ws, &["rev-list", "--count", "HEAD..@{u}"]).await?.trim().parse().unwrap_or(0);
        if behind == 0 {
            event(self.emit, ws, "uptodate", 0, String::new());
            return Ok(None);
        }
        let root = st.root.clone();
        let to = git::git(ws, &["rev-parse", "--short", "@{u}"]).await?.trim().to_string();
        let mut list = load_updates(&root);

        // Already documented this exact upstream state: only retry the pull.
        let existing = list.iter().position(|u| u.to == to && !u.pulled);
        let mut u = match existing {
            Some(i) => list[i].clone(),
            None => {
                let raw = git::git(ws, &["log", "HEAD..@{u}", "--format=%h%x1f%an%x1f%ar%x1f%s"]).await?;
                let commits: Vec<IncomingCommit> = raw
                    .lines()
                    .filter_map(|l| {
                        let p: Vec<&str> = l.split('\x1f').collect();
                        (p.len() == 4).then(|| IncomingCommit { short: p[0].into(), author: p[1].into(), when: p[2].into(), subject: p[3].into() })
                    })
                    .collect();
                let stat = git::git(ws, &["diff", "--stat", "HEAD...@{u}"]).await.unwrap_or_default();
                let summary = if self.cfg.document {
                    let patch = git::git(ws, &["diff", "--no-color", "HEAD...@{u}"]).await.unwrap_or_default();
                    let list_txt = commits.iter().map(|c| format!("- {} ({})", c.subject, c.author)).collect::<Vec<_>>().join("\n");
                    summarize(&Ollama::new(&self.config.ollama_url), self.config, &list_txt, &stat, &crate::agent::clip(&patch, 9000))
                        .await
                        .unwrap_or_else(|e| format!("_AI summary unavailable: {e}_"))
                } else {
                    String::new()
                };
                Update {
                    id: format!("u{}", &uuid::Uuid::new_v4().simple().to_string()[..8]),
                    at: chrono::Local::now().to_rfc3339(),
                    branch: st.branch.clone(),
                    upstream: upstream.clone(),
                    from: git::git(ws, &["rev-parse", "--short", "HEAD"]).await?.trim().to_string(),
                    to: to.clone(),
                    commits,
                    stat,
                    summary,
                    pulled: false,
                    note: String::new(),
                }
            }
        };
        event(self.emit, ws, "incoming", behind, format!("{behind} new commit{} on {upstream}", if behind == 1 { "" } else { "s" }));

        if self.cfg.auto_pull || self.force_pull {
            let fresh = git::status(ws).await?;
            u.note = if self.agent_busy {
                "an agent is working in this project".into()
            } else if fresh.busy.is_some() {
                format!("a {} is in progress", fresh.busy.unwrap_or_default())
            } else if fresh.dirty() && self.cfg.pull_mode != "rebase" {
                "you have uncommitted changes".into()
            } else {
                match git::pull(ws, self.cfg.pull_mode == "rebase").await {
                    Ok(_) => {
                        u.pulled = true;
                        String::new()
                    }
                    Err(e) => {
                        // Never leave the repository mid-rebase.
                        if git::status(ws).await.map(|s| s.busy.as_deref() == Some("rebase")).unwrap_or(false) {
                            let _ = git::git(ws, &["rebase", "--abort"]).await;
                        }
                        let msg = e.to_string();
                        if msg.contains("Not possible to fast-forward") || msg.contains("diverged") {
                            "your branch and the remote have diverged; pull with rebase or merge manually".into()
                        } else {
                            msg.lines().next().unwrap_or("pull failed").to_string()
                        }
                    }
                }
            };
            if u.pulled {
                event(self.emit, ws, "pulled", behind, format!("Pulled {behind} commit{} from {upstream}", if behind == 1 { "" } else { "s" }));
            } else {
                event(self.emit, ws, "pending", behind, format!("Not pulled: {}", u.note));
            }
        } else {
            u.note = "auto-pull is off".into();
        }

        match existing {
            Some(i) => list[i] = u.clone(),
            None => list.push(u.clone()),
        }
        save_updates(&root, &list)?;
        if self.cfg.document && !self.cfg.doc_file.trim().is_empty() && existing.is_none() {
            write_doc(Path::new(&root), self.cfg.doc_file.trim(), &u)?;
        }
        Ok(Some(u))
    }
}
