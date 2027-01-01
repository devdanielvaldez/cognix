use crate::agent::{self, AgentSpec, Ctx};
use crate::events::Event;
use crate::skills;
use regex::Regex;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

pub const ALL: &[&str] = &[
    "read_file", "write_file", "edit_file", "list_dir", "glob", "grep", "bash", "web_fetch", "todo_write",
    "spawn_agent", "use_skill", "search_skills", "create_skill", "rag_search", "read_document", "remember", "claude_code",
];
pub const MUTATING: &[&str] = &["write_file", "edit_file", "bash", "create_skill", "remember"];
pub const READ_ONLY: &[&str] = &["read_file", "read_document", "list_dir", "glob", "grep", "web_fetch", "rag_search", "use_skill", "search_skills"];

pub struct ToolOut {
    pub ok: bool,
    pub content: String,
    pub diff: Option<String>,
}

impl ToolOut {
    fn ok(c: impl Into<String>) -> Self {
        Self { ok: true, content: c.into(), diff: None }
    }
    fn err(c: impl Into<String>) -> Self {
        Self { ok: false, content: c.into(), diff: None }
    }
}

/// Map Claude Code tool names (from agent templates) to ours.
pub fn normalize(name: &str) -> Option<&'static str> {
    Some(match name.trim() {
        "Read" | "read_file" => "read_file",
        "Write" | "write_file" => "write_file",
        "Edit" | "MultiEdit" | "edit_file" => "edit_file",
        "Bash" | "bash" => "bash",
        "Grep" | "grep" => "grep",
        "Glob" | "glob" => "glob",
        "LS" | "list_dir" => "list_dir",
        "WebFetch" | "WebSearch" | "web_fetch" => "web_fetch",
        "TodoWrite" | "todo_write" => "todo_write",
        "Task" | "Agent" | "spawn_agent" => "spawn_agent",
        "Skill" | "use_skill" => "use_skill",
        "rag_search" => "rag_search",
        _ => return None,
    })
}

fn prop(t: &str, d: &str) -> Value {
    json!({ "type": t, "description": d })
}

fn spec(name: &str, desc: &str, props: Value, required: &[&str]) -> Value {
    json!({
        "type": "function",
        "function": {
            "name": name,
            "description": desc,
            "parameters": { "type": "object", "properties": props, "required": required }
        }
    })
}

pub fn specs(names: &[String]) -> Vec<Value> {
    names.iter().filter_map(|n| spec_for(n)).collect()
}

fn spec_for(name: &str) -> Option<Value> {
    Some(match name {
        "read_file" => spec("read_file", "Read a text file with line numbers. Use offset/limit for large files.",
            json!({ "path": prop("string", "File path (relative to workspace or absolute)"),
                    "offset": prop("integer", "1-based start line"), "limit": prop("integer", "Max lines (default 2000)") }), &["path"]),
        "write_file" => spec("write_file", "Create or overwrite a file with the full content.",
            json!({ "path": prop("string", "File path"), "content": prop("string", "Complete file content") }), &["path", "content"]),
        "edit_file" => spec("edit_file", "Replace an exact string in a file. old_string must be unique unless replace_all is true. Read the file first.",
            json!({ "path": prop("string", "File path"), "old_string": prop("string", "Exact text to replace"),
                    "new_string": prop("string", "Replacement text"), "replace_all": prop("boolean", "Replace every occurrence") }),
            &["path", "old_string", "new_string"]),
        "list_dir" => spec("list_dir", "List a directory (respects .gitignore).", json!({ "path": prop("string", "Directory, default workspace root") }), &[]),
        "glob" => spec("glob", "Find files by glob pattern, e.g. `src/**/*.rs`.",
            json!({ "pattern": prop("string", "Glob pattern"), "path": prop("string", "Base directory") }), &["pattern"]),
        "grep" => spec("grep", "Search file contents with a regex. Returns path:line: text.",
            json!({ "pattern": prop("string", "Regular expression"), "path": prop("string", "Directory or file"),
                    "glob": prop("string", "Only files matching this glob, e.g. *.ts") }), &["pattern"]),
        "bash" => spec("bash", "Run a shell command in the workspace (build, test, git, package managers). Returns stdout+stderr.",
            json!({ "command": prop("string", "Shell command"), "timeout_secs": prop("integer", "Timeout, default 120") }), &["command"]),
        "web_fetch" => spec("web_fetch", "Fetch a URL and return its readable text.", json!({ "url": prop("string", "http(s) URL") }), &["url"]),
        "todo_write" => spec("todo_write", "Write the full task list for this job. Statuses: pending, in_progress, done. Keep exactly one in_progress.",
            json!({ "todos": { "type": "array", "items": { "type": "object", "properties": {
                "content": prop("string", "Task"), "status": prop("string", "pending | in_progress | done") }, "required": ["content", "status"] } } }),
            &["todos"]),
        "spawn_agent" => spec("spawn_agent",
            "Create a specialized sub-agent and delegate a self-contained task to it. You design its role and instructions. It has its own context and tools and returns a report. Use for parallelizable or specialized work (research, implementation of a module, review, tests).",
            json!({ "name": prop("string", "Short agent name, e.g. 'TestWriter'"),
                    "role": prop("string", "What this agent is an expert in"),
                    "instructions": prop("string", "System instructions defining how it should work"),
                    "task": prop("string", "Complete, self-contained task with all needed context"),
                    "model_role": prop("string", "coder | reasoner | fast | main (picks the configured local model)"),
                    "template": prop("string", "Optional agent template name to base it on"),
                    "read_only": prop("boolean", "Restrict to read-only tools") }),
            &["name", "role", "task"]),
        "use_skill" => spec("use_skill", "Load a skill's full instructions by name, then follow them.", json!({ "name": prop("string", "Skill name") }), &["name"]),
        "search_skills" => spec("search_skills", "Search installed skills (Cognix + Claude Code) by keywords.", json!({ "query": prop("string", "Keywords") }), &["query"]),
        "create_skill" => spec("create_skill", "Save a reusable skill (SKILL.md) so future sessions can use it.",
            json!({ "name": prop("string", "kebab-case name"), "description": prop("string", "When to use it (one sentence)"),
                    "instructions": prop("string", "Markdown instructions/steps"), "scope": prop("string", "global | project") }),
            &["name", "description", "instructions"]),
        "rag_search" => spec("rag_search", "Search the user's local knowledge base (indexed documents) and return relevant passages with sources.",
            json!({ "query": prop("string", "What to look for"), "collection": prop("string", "Collection name, default all"),
                    "k": prop("integer", "Number of passages, default 6") }), &["query"]),
        "claude_code" => spec("claude_code",
            "Escalate to Claude Code, a much stronger cloud coding agent that works directly in this workspace. Use it when a task is beyond you: you failed twice at the same problem, a tricky bug resists debugging, or a large multi-file change needs careful reasoning. It cannot see this conversation, so give it a complete, self-contained task with the goal, relevant files and what you already tried. Don't use it for simple things you can do with local tools.",
            json!({ "task": prop("string", "Complete, self-contained task description"),
                    "allow_edits": prop("boolean", "Let it edit files (default true). false = analysis/plan only") }),
            &["task"]),
        "read_document" => spec("read_document",
            "Read the text of any document: PDF, Word, Excel/ODS (as CSV per sheet), PowerPoint, OpenDocument, EPUB, RTF, HTML, CSV, code or text. Use it for attachments that were truncated and for non-plain-text files; use read_file for source code you will edit.",
            json!({ "path": prop("string", "File path"), "chunk": prop("integer", "Read this part (0-based) of a document that was split into parts"),
                    "offset": prop("integer", "Character offset to start from (default 0)"),
                    "limit": prop("integer", "Characters to return (default 20000)") }), &["path"]),
        "remember" => spec("remember", "Persist a durable fact about this project or the user's preferences into COGNIX.md.",
            json!({ "fact": prop("string", "One concise fact") }), &["fact"]),
        _ => return None,
    })
}

fn s<'a>(a: &'a Value, k: &str) -> &'a str {
    a[k].as_str().unwrap_or("")
}

fn resolve(ctx: &Ctx, p: &str) -> PathBuf {
    let p = p.trim();
    let p = if let Some(rest) = p.strip_prefix("~/") { dirs::home_dir().unwrap_or_default().join(rest) } else { PathBuf::from(p) };
    if p.is_absolute() { p } else { ctx.workspace.join(p) }
}

fn truncate_mid(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let head = floor(s, max * 2 / 3);
    let tail = ceil(s, s.len() - max / 3);
    format!("{}\n\n… [{} chars elided] …\n\n{}", &s[..head], s.len() - max, &s[tail..])
}
fn floor(s: &str, mut i: usize) -> usize {
    while !s.is_char_boundary(i) { i -= 1; }
    i
}
fn ceil(s: &str, mut i: usize) -> usize {
    while !s.is_char_boundary(i) { i += 1; }
    i
}

pub(crate) fn diff(path: &str, before: &str, after: &str) -> String {
    similar::TextDiff::from_lines(before, after)
        .unified_diff()
        .context_radius(3)
        .header(&format!("a/{path}"), &format!("b/{path}"))
        .to_string()
}

pub fn dangerous(cmd: &str) -> bool {
    let re = Regex::new(r"(rm\s+-[a-zA-Z]*[rf][a-zA-Z]*\s+(/|~|\$HOME)(\s|$))|mkfs|dd\s+if=|:\(\)\s*\{|shutdown|reboot|>\s*/dev/sd|chmod\s+-R\s+777\s+/|git\s+push\s+.*--force").unwrap();
    re.is_match(cmd)
}

pub(crate) async fn approve(ctx: &Arc<Ctx>, agent: &AgentSpec, name: &str, args: &Value) -> bool {
    let mode = ctx.config.permission_mode.as_str();
    if mode == "plan" {
        return false;
    }
    let outside = ["write_file", "edit_file"].contains(&name) && !resolve(ctx, s(args, "path")).starts_with(&ctx.workspace);
    let risky = name == "bash" && dangerous(s(args, "command"));
    if mode == "auto" && !outside && !risky {
        return true;
    }
    if !risky && ctx.approvals.always.lock().unwrap().contains(name) {
        return true;
    }
    let reason = if name == "claude_code" {
        "Sends this task, and any files Claude Code reads, to Anthropic. It can edit files in the workspace (not covered by Cognix undo).".to_string()
    } else if risky {
        "Potentially destructive command".to_string()
    } else if outside {
        "Writes outside the workspace".to_string()
    } else {
        format!("{} wants to run {}", agent.name, name)
    };
    ctx.approvals.request(ctx, &agent.id, name, args, reason).await
}

/// claude_code only mutates when it may edit; in plan mode it still runs, read-only.
fn claude_edits(ctx: &Ctx, args: &Value) -> bool {
    ctx.config.permission_mode != "plan" && args["allow_edits"].as_bool().unwrap_or(true)
}

pub async fn execute(ctx: &Arc<Ctx>, agent: &AgentSpec, name: &str, args: &Value) -> ToolOut {
    let mutating = MUTATING.contains(&name) || (name == "claude_code" && claude_edits(ctx, args));
    if mutating && !approve(ctx, agent, name, args).await {
        return ToolOut::err(if ctx.config.permission_mode == "plan" {
            "Denied: plan mode is read-only. Describe the change instead.".to_string()
        } else {
            "The user denied this action. Choose a different approach or ask the user.".to_string()
        });
    }
    match run(ctx, agent, name, args).await {
        Ok(o) => o,
        Err(e) => ToolOut::err(format!("Error: {e}")),
    }
}

async fn run(ctx: &Arc<Ctx>, agent: &AgentSpec, name: &str, a: &Value) -> anyhow::Result<ToolOut> {
    Ok(match name {
        "read_file" => {
            let p = resolve(ctx, s(a, "path"));
            let text = std::fs::read_to_string(&p).map_err(|e| anyhow::anyhow!("{}: {e}", p.display()))?;
            let offset = a["offset"].as_u64().unwrap_or(1).max(1) as usize;
            let limit = a["limit"].as_u64().unwrap_or(2000) as usize;
            let total = text.lines().count();
            let mut out: String = text
                .lines()
                .enumerate()
                .skip(offset - 1)
                .take(limit)
                .map(|(i, l)| format!("{:>5}\t{}\n", i + 1, l))
                .collect();
            if offset - 1 + limit < total {
                out.push_str(&format!("… ({} more lines; use offset)\n", total - (offset - 1 + limit)));
            }
            ToolOut::ok(truncate_mid(&out, 60_000))
        }
        "write_file" => {
            let p = resolve(ctx, s(a, "path"));
            let content = s(a, "content");
            let before = std::fs::read_to_string(&p).ok();
            ctx.checkpoint(&p, before.clone());
            if let Some(dir) = p.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(&p, content)?;
            let rel = rel(ctx, &p);
            ToolOut {
                ok: true,
                content: format!("{} {} ({} lines)", if before.is_some() { "Overwrote" } else { "Created" }, rel, content.lines().count()),
                diff: Some(diff(&rel, before.as_deref().unwrap_or(""), content)),
            }
        }
        "edit_file" => {
            let p = resolve(ctx, s(a, "path"));
            let before = std::fs::read_to_string(&p).map_err(|e| anyhow::anyhow!("{}: {e}", p.display()))?;
            let (old, new) = (s(a, "old_string"), s(a, "new_string"));
            if old.is_empty() {
                anyhow::bail!("old_string is empty");
            }
            let n = before.matches(old).count();
            if n == 0 {
                anyhow::bail!("old_string not found in {}. Re-read the file and copy the exact text (including indentation).", rel(ctx, &p));
            }
            let all = a["replace_all"].as_bool().unwrap_or(false);
            if n > 1 && !all {
                anyhow::bail!("old_string occurs {n} times; add surrounding context to make it unique or set replace_all");
            }
            let after = if all { before.replace(old, new) } else { before.replacen(old, new, 1) };
            ctx.checkpoint(&p, Some(before.clone()));
            std::fs::write(&p, &after)?;
            let rel = rel(ctx, &p);
            ToolOut { ok: true, content: format!("Edited {rel} ({} replacement{})", if all { n } else { 1 }, if n > 1 && all { "s" } else { "" }), diff: Some(diff(&rel, &before, &after)) }
        }
        "list_dir" => {
            let p = resolve(ctx, if s(a, "path").is_empty() { "." } else { s(a, "path") });
            let mut rows = vec![];
            for e in ignore::WalkBuilder::new(&p).max_depth(Some(1)).hidden(false).build().flatten().skip(1) {
                if e.file_name() == ".git" {
                    continue;
                }
                let md = e.metadata().ok();
                let is_dir = md.as_ref().map_or(false, |m| m.is_dir());
                let name = e.file_name().to_string_lossy();
                rows.push(if is_dir { format!("{name}/") } else { format!("{name}  ({} B)", md.map_or(0, |m| m.len())) });
            }
            rows.sort();
            ToolOut::ok(if rows.is_empty() { "(empty)".into() } else { rows.join("\n") })
        }
        "glob" => {
            let base = resolve(ctx, if s(a, "path").is_empty() { "." } else { s(a, "path") });
            let pat = s(a, "pattern");
            let pat = if pat.contains('/') || pat.starts_with("**") { pat.to_string() } else { format!("**/{pat}") };
            let m = globset::GlobBuilder::new(&pat).literal_separator(false).build()?.compile_matcher();
            let mut hits: Vec<String> = ignore::WalkBuilder::new(&base)
                .build()
                .flatten()
                .filter(|e| e.file_type().map_or(false, |t| t.is_file()))
                .filter_map(|e| e.path().strip_prefix(&base).ok().map(|r| r.to_string_lossy().to_string()))
                .filter(|r| m.is_match(r))
                .take(500)
                .collect();
            hits.sort();
            ToolOut::ok(if hits.is_empty() { "No matches".into() } else { hits.join("\n") })
        }
        "grep" => {
            let re = Regex::new(s(a, "pattern"))?;
            let base = resolve(ctx, if s(a, "path").is_empty() { "." } else { s(a, "path") });
            let filter = match s(a, "glob") {
                "" => None,
                g => Some(globset::Glob::new(&if g.contains('/') { g.to_string() } else { format!("**/{g}") })?.compile_matcher()),
            };
            let mut out = vec![];
            'files: for e in ignore::WalkBuilder::new(&base).build().flatten() {
                if !e.file_type().map_or(false, |t| t.is_file()) || e.metadata().map_or(true, |m| m.len() > 2_000_000) {
                    continue;
                }
                let rp = e.path().strip_prefix(&ctx.workspace).unwrap_or(e.path()).to_string_lossy().to_string();
                if let Some(f) = &filter {
                    if !f.is_match(&rp) {
                        continue;
                    }
                }
                let Ok(text) = std::fs::read_to_string(e.path()) else { continue };
                for (i, line) in text.lines().enumerate() {
                    if re.is_match(line) {
                        out.push(format!("{rp}:{}: {}", i + 1, line.trim().chars().take(240).collect::<String>()));
                        if out.len() >= 250 {
                            out.push("… (truncated at 250 matches)".into());
                            break 'files;
                        }
                    }
                }
            }
            ToolOut::ok(if out.is_empty() { "No matches".into() } else { out.join("\n") })
        }
        "bash" => {
            let cmd = s(a, "command");
            let secs = a["timeout_secs"].as_u64().unwrap_or(120).min(1800);
            let child = tokio::process::Command::new(if cfg!(windows) { "cmd" } else { "sh" })
                .arg(if cfg!(windows) { "/C" } else { "-c" })
                .arg(cmd)
                .current_dir(&ctx.workspace)
                .stdin(std::process::Stdio::null())
                .kill_on_drop(true)
                .output();
            match tokio::time::timeout(Duration::from_secs(secs), child).await {
                Err(_) => ToolOut::err(format!("Timed out after {secs}s")),
                Ok(r) => {
                    let o = r?;
                    let mut text = String::from_utf8_lossy(&o.stdout).to_string();
                    let err = String::from_utf8_lossy(&o.stderr);
                    if !err.trim().is_empty() {
                        text.push_str(&format!("\n[stderr]\n{err}"));
                    }
                    let code = o.status.code().unwrap_or(-1);
                    let text = truncate_mid(text.trim(), 30_000);
                    ToolOut { ok: o.status.success(), content: format!("{}\n[exit {code}]", if text.is_empty() { "(no output)" } else { &text }), diff: None }
                }
            }
        }
        "web_fetch" => {
            let url = s(a, "url");
            let body = reqwest::Client::builder()
                .timeout(Duration::from_secs(30))
                .user_agent("Cognix/0.1")
                .build()?
                .get(url)
                .send()
                .await?
                .text()
                .await?;
            ToolOut::ok(truncate_mid(&html_to_text(&body), 25_000))
        }
        "todo_write" => {
            (ctx.emit)(Event::Todos { agent_id: agent.id.clone(), todos: a["todos"].clone() });
            let n = a["todos"].as_array().map_or(0, |t| t.len());
            ToolOut::ok(format!("Task list updated ({n} items). Continue with the in_progress item."))
        }
        "spawn_agent" => {
            let template = ctx.templates.iter().find(|t| t.name == s(a, "template")).cloned();
            let model_role = match s(a, "model_role") { "" => "main", r => r };
            let model = template
                .as_ref()
                .and_then(|t| t.model.clone())
                .filter(|m| m.contains(':')) // Claude model aliases like "sonnet" aren't local models
                .unwrap_or_else(|| ctx.config.model_for(model_role));
            let mut instructions = s(a, "instructions").to_string();
            if let Some(t) = &template {
                instructions = format!("{}\n\n{}", t.system, instructions);
            }
            let tools = if a["read_only"].as_bool() == Some(true) {
                Some(READ_ONLY.iter().map(|s| s.to_string()).collect())
            } else {
                template.as_ref().and_then(|t| t.tools.as_ref()).map(|ts| ts.iter().filter_map(|t| normalize(t)).map(String::from).collect())
            };
            let child = AgentSpec {
                id: format!("{}-{}", agent.id, &uuid::Uuid::new_v4().to_string()[..6]),
                name: s(a, "name").to_string(),
                role: s(a, "role").to_string(),
                model,
                system_extra: instructions,
                task: s(a, "task").to_string(),
                tools,
                depth: agent.depth + 1,
                parent: Some(agent.id.clone()),
                primary: false,
            };
            let task = child.task.clone();
            let out = agent::run_agent(ctx.clone(), child, vec![crate::ollama::Message::user(task)]).await?;
            ToolOut::ok(format!("Sub-agent report:\n{}", truncate_mid(&out.text, 12_000)))
        }
        "use_skill" => {
            let name = s(a, "name");
            match ctx.skills.iter().find(|sk| sk.name == name).or_else(|| ctx.skills.iter().find(|sk| sk.name.ends_with(name))) {
                Some(sk) => ToolOut::ok(format!(
                    "# Skill: {}\nSkill directory: {} (scripts/references are relative to it; run them with bash)\n\n{}",
                    sk.name, sk.dir, truncate_mid(&sk.body(), 30_000)
                )),
                None => ToolOut::err(format!("No skill named '{name}'. Use search_skills.")),
            }
        }
        "search_skills" => {
            let hits = skills::rank(&ctx.skills, s(a, "query"), 12, |sk| (sk.name.clone(), sk.description.clone()));
            ToolOut::ok(if hits.is_empty() {
                "No matching skills".into()
            } else {
                hits.iter().map(|sk| format!("- {}: {}", sk.name, sk.description.chars().take(220).collect::<String>())).collect::<Vec<_>>().join("\n")
            })
        }
        "create_skill" => {
            let dir = if s(a, "scope") == "project" { ctx.workspace.join(".cognix/skills") } else { skills::cognix_skills_dir() };
            let p = skills::create_skill(&dir, s(a, "name"), s(a, "description"), s(a, "instructions"))?;
            skills::invalidate();
            ToolOut::ok(format!("Skill saved to {}. It is available from the next message on.", p.display()))
        }
        "rag_search" => {
            let k = a["k"].as_u64().unwrap_or(6) as usize;
            let names: Vec<String> = match s(a, "collection") {
                "" => ctx.rag.list().into_iter().map(|c| c.name).collect(),
                c => vec![c.to_string()],
            };
            if names.is_empty() {
                return Ok(ToolOut::err("The knowledge base is empty. Ask the user to index documents in Knowledge."));
            }
            let hits = ctx.rag.search_many(&ctx.ollama, &names, s(a, "query"), k).await?;
            ToolOut::ok(if hits.is_empty() { "No relevant passages".into() } else { crate::rag::format_hits(&hits) })
        }
        "read_document" => {
            let p = resolve(ctx, s(a, "path"));
            let (offset, limit) = (a["offset"].as_u64().unwrap_or(0) as usize, a["limit"].as_u64().unwrap_or(20_000).min(60_000) as usize);
            let chunk = a["chunk"].as_u64().map(|c| c as usize);
            let size = crate::digest::chunk_chars(ctx.config.num_ctx);
            let text = tokio::task::spawn_blocking(move || match chunk {
                Some(c) => crate::docs::read_chunk(&p, c, size),
                None => crate::docs::read_window(&p, offset, limit),
            })
            .await??;
            ToolOut::ok(text)
        }
        "remember" => {
            let p = ctx.workspace.join("COGNIX.md");
            let mut text = std::fs::read_to_string(&p).unwrap_or_else(|_| "# Project memory\n".into());
            if !text.contains("## Memory") {
                text.push_str("\n## Memory\n");
            }
            text.push_str(&format!("- {}\n", s(a, "fact").trim()));
            ctx.checkpoint(&p, std::fs::read_to_string(&p).ok());
            std::fs::write(&p, text)?;
            ToolOut::ok("Saved to COGNIX.md")
        }
        "claude_code" => {
            let (emit, turn_id) = (ctx.emit.clone(), ctx.turn_id.clone());
            let progress = move |detail: String| emit(Event::Phase { turn_id: turn_id.clone(), phase: "claude".into(), detail: format!("Claude Code · {detail}") });
            let r = crate::claude::run(&ctx.config, &ctx.workspace, s(a, "task"), claude_edits(ctx, a), &progress).await?;
            ToolOut { ok: r.ok, content: truncate_mid(&r.report, 30_000), diff: None }
        }
        other => ToolOut::err(format!("Unknown tool '{other}'. Available: {}", ALL.join(", "))),
    })
}

fn rel(ctx: &Ctx, p: &Path) -> String {
    p.strip_prefix(&ctx.workspace).unwrap_or(p).to_string_lossy().to_string()
}

pub fn html_to_text(html: &str) -> String {
    if !html.contains('<') {
        return html.to_string();
    }
    let mut t = html.to_string();
    for tag in ["script", "style", "noscript", "svg", "head"] {
        let re = Regex::new(&format!(r"(?is)<{tag}[\s>].*?</{tag}>")).unwrap();
        t = re.replace_all(&t, "").into_owned();
    }
    let re_block = Regex::new(r"(?i)</?(p|div|br|li|h[1-6]|tr|section|article|pre)[^>]*>").unwrap();
    let re_tag = Regex::new(r"(?s)<[^>]+>").unwrap();
    let re_ws = Regex::new(r"\n\s*\n+").unwrap();
    let t = re_block.replace_all(&t, "\n");
    let t = re_tag.replace_all(&t, "");
    let t = t.replace("&nbsp;", " ").replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'");
    re_ws.replace_all(&t, "\n\n").trim().to_string()
}
