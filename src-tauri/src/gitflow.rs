//! Git flows: user-defined pipelines (branch → stage → check → commit → pull → push → PR) that run
//! on demand or on autopilot (after an agent turn, on an interval, or once changes settle).

use crate::config::{home, Config};
use crate::events::{Emitter, Event};
use crate::git::{self, Status};
use crate::ollama::{Message, Ollama};
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Trigger {
    /// manual | after_turn | interval | on_change
    pub kind: String,
    pub minutes: u64,
    pub idle_secs: u64,
}

impl Default for Trigger {
    fn default() -> Self {
        Self { kind: "manual".into(), minutes: 30, idle_secs: 120 }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Step {
    /// branch | stage | check | commit | pull | push | pr
    pub kind: String,
    /// branch: name pattern with {date} and {slug}
    pub pattern: String,
    /// branch/push/pr: branches that are never committed or pushed to directly
    pub protected: Vec<String>,
    /// check: shell command that must succeed
    pub command: String,
    /// commit/pr: write the message with the local model
    pub ai: bool,
    /// pull: rebase instead of fast-forward only
    pub rebase: bool,
    /// pr: target branch
    pub base: String,
    pub draft: bool,
    /// push: allow pushing to a protected branch
    pub allow_protected: bool,
}

impl Default for Step {
    fn default() -> Self {
        Self {
            kind: "stage".into(),
            pattern: "cognix/{date}-{slug}".into(),
            protected: vec!["main".into(), "master".into()],
            command: String::new(),
            ai: true,
            rebase: true,
            base: "main".into(),
            draft: true,
            allow_protected: false,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Flow {
    pub id: String,
    pub name: String,
    pub description: String,
    pub enabled: bool,
    pub trigger: Trigger,
    pub steps: Vec<Step>,
}

impl Default for Flow {
    fn default() -> Self {
        Self { id: new_id(), name: "New flow".into(), description: String::new(), enabled: false, trigger: Trigger::default(), steps: vec![] }
    }
}

fn new_id() -> String {
    format!("f{}", &uuid::Uuid::new_v4().simple().to_string()[..8])
}

fn step(kind: &str) -> Step {
    Step { kind: kind.into(), ..Default::default() }
}

/// Starter flows, created disabled on first use.
pub fn presets() -> Vec<Flow> {
    vec![
        Flow {
            id: "checkpoint".into(),
            name: "Checkpoint commits".into(),
            description: "After every agent turn that changes files, commit the work on a feature branch with an AI-written message.".into(),
            trigger: Trigger { kind: "after_turn".into(), ..Default::default() },
            steps: vec![step("branch"), step("stage"), step("commit")],
            ..Default::default()
        },
        Flow {
            id: "ship".into(),
            name: "Ship as pull request".into(),
            description: "Branch, commit, sync with the remote, push and open a draft PR. Add a check step to gate on your tests.".into(),
            trigger: Trigger::default(),
            steps: vec![step("branch"), step("stage"), step("commit"), step("pull"), step("push"), step("pr")],
            ..Default::default()
        },
        Flow {
            id: "autosave".into(),
            name: "Auto-save idle changes".into(),
            description: "When changes stop moving for 5 minutes, commit them and push the branch as a backup.".into(),
            trigger: Trigger { kind: "on_change".into(), idle_secs: 300, ..Default::default() },
            steps: vec![step("branch"), step("stage"), step("commit"), step("push")],
            ..Default::default()
        },
    ]
}

fn path() -> PathBuf {
    home().join("git-flows.json")
}

pub fn load() -> Vec<Flow> {
    match std::fs::read_to_string(path()) {
        Ok(t) => serde_json::from_str(&t).unwrap_or_default(),
        Err(_) => presets(),
    }
}

pub fn save(flows: &[Flow]) -> Result<()> {
    std::fs::write(path(), serde_json::to_string_pretty(flows)?)?;
    Ok(())
}

// ───────────────────────────── AI helpers ─────────────────────────────

pub struct GitAi<'a> {
    pub ollama: &'a Ollama,
    pub config: &'a Config,
}

impl GitAi<'_> {
    fn model(&self) -> String {
        self.config.model_for("fast")
    }

    async fn json(&self, system: &str, user: String, schema: Value) -> Result<Value> {
        self.ollama
            .chat_json(&self.model(), &[Message::system(system), Message::user(user)], schema, json!({ "temperature": 0.2, "num_ctx": self.config.num_ctx }))
            .await
    }

    pub async fn commit_message(&self, ws: &Path) -> Result<(String, String)> {
        let changes = git::change_summary(ws, 12_000).await?;
        if changes.trim().is_empty() {
            bail!("No changes to describe");
        }
        let v = self
            .json(
                "You write git commit messages in the Conventional Commits style. subject: '<type>(<optional scope>): <summary>', imperative mood, at most 72 characters, types: feat, fix, refactor, docs, test, chore, perf, style, build, ci. body: optional, 1-4 short lines explaining what changed and why, or empty. Describe only what the diff shows. Write in English.",
                format!("Changes:\n{changes}"),
                json!({ "type": "object", "properties": { "subject": { "type": "string" }, "body": { "type": "string" } }, "required": ["subject", "body"] }),
            )
            .await?;
        let subject = v["subject"].as_str().unwrap_or("").lines().next().unwrap_or("").trim().to_string();
        if subject.is_empty() {
            bail!("The model returned an empty commit message");
        }
        Ok((subject, v["body"].as_str().unwrap_or("").trim().to_string()))
    }

    async fn pr_text(&self, ws: &Path, base: &str) -> Result<(String, String)> {
        let range = format!("origin/{base}..HEAD");
        let commits = git::git(ws, &["log", &range, "--format=- %s%n%b"]).await.unwrap_or_default();
        let stat = git::git(ws, &["diff", "--stat", &format!("origin/{base}...HEAD")]).await.unwrap_or_default();
        let v = self
            .json(
                "You write GitHub pull request descriptions. title: concise, at most 70 characters. body: Markdown with a '## Summary' section (2-5 bullets) and a '## Changes' section listing notable files. Describe only what the commits and diffstat show. Write in English.",
                format!("Commits:\n{}\n\nDiffstat:\n{}", crate::agent::clip(&commits, 6000), crate::agent::clip(&stat, 3000)),
                json!({ "type": "object", "properties": { "title": { "type": "string" }, "body": { "type": "string" } }, "required": ["title", "body"] }),
            )
            .await?;
        Ok((v["title"].as_str().unwrap_or("").trim().to_string(), v["body"].as_str().unwrap_or("").trim().to_string()))
    }

    /// Turn a plain-language description into a flow.
    pub async fn draft_flow(&self, description: &str) -> Result<Flow> {
        let schema = json!({
            "type": "object",
            "properties": {
                "name": { "type": "string" },
                "description": { "type": "string" },
                "trigger": { "type": "object", "properties": {
                    "kind": { "type": "string", "enum": ["manual", "after_turn", "interval", "on_change"] },
                    "minutes": { "type": "integer" }, "idle_secs": { "type": "integer" } }, "required": ["kind"] },
                "steps": { "type": "array", "items": { "type": "object", "properties": {
                    "kind": { "type": "string", "enum": ["branch", "stage", "check", "commit", "pull", "push", "pr"] },
                    "pattern": { "type": "string" }, "command": { "type": "string" }, "ai": { "type": "boolean" },
                    "rebase": { "type": "boolean" }, "base": { "type": "string" }, "draft": { "type": "boolean" },
                    "allow_protected": { "type": "boolean" } }, "required": ["kind"] } }
            },
            "required": ["name", "description", "trigger", "steps"]
        });
        let v = self
            .json(
                "You design git automation flows for a coding assistant. A flow has a trigger and ordered steps.\n\
                 Triggers: manual; after_turn (after the AI agent changes files); interval (every `minutes`); on_change (when uncommitted changes have been idle for `idle_secs`).\n\
                 Steps: branch (switch to a new branch named from `pattern` with {date} and {slug} when on main/master), stage (git add -A), \
                 check (run `command`, e.g. 'npm test'; stops the flow if it fails), commit (`ai`: AI-written Conventional Commit message), \
                 pull (`rebase`), push (never force; `allow_protected` lets it push to main/master), pr (open a GitHub PR into `base`, `draft`).\n\
                 Order steps sensibly: branch before commit, stage before commit, check before commit or push, pull before push, push before pr. \
                 Only add steps the user asked for or clearly implied. name: short title. description: one sentence. Write in English.",
                description.to_string(),
                schema,
            )
            .await?;
        let mut f: Flow = serde_json::from_value(v)?;
        f.id = new_id();
        f.enabled = false;
        // Fill per-kind defaults the model left out (serde already did for missing fields).
        f.steps.retain(|s| ["branch", "stage", "check", "commit", "pull", "push", "pr"].contains(&s.kind.as_str()));
        Ok(f)
    }
}

// ───────────────────────────── runner ─────────────────────────────

pub struct Runner<'a> {
    pub ws: &'a Path,
    pub ai: GitAi<'a>,
    pub emit: &'a Emitter,
    pub run_id: String,
    pub flow: &'a Flow,
    pub reason: &'a str,
}

fn slugify(s: &str) -> String {
    let s: String = s.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    s.split('-').filter(|p| !p.is_empty()).take(5).collect::<Vec<_>>().join("-")
}

impl Runner<'_> {
    fn log(&self, step: &str, status: &str, detail: impl Into<String>) {
        (self.emit)(Event::GitLog {
            run_id: self.run_id.clone(),
            flow: self.flow.name.clone(),
            step: step.into(),
            status: status.into(),
            detail: detail.into(),
            at: chrono::Local::now().to_rfc3339(),
        });
    }

    /// Run every step in order; a failing step stops the flow. Returns whether it completed.
    pub async fn run(&self) -> bool {
        self.log("flow", "start", self.reason);
        let st = match git::status(self.ws).await {
            Ok(s) if s.repo => s,
            Ok(_) => {
                self.log("flow", "err", "The working folder is not a git repository");
                return false;
            }
            Err(e) => {
                self.log("flow", "err", e.to_string());
                return false;
            }
        };
        if let Some(op) = &st.busy {
            self.log("flow", "skip", format!("A {op} is in progress; resolve it first"));
            return false;
        }
        if st.detached {
            self.log("flow", "skip", "HEAD is detached; check out a branch first");
            return false;
        }
        for s in &self.flow.steps {
            self.log(&s.kind, "running", "");
            match self.step(s).await {
                Ok(Some(detail)) => self.log(&s.kind, "ok", detail),
                Ok(None) => self.log(&s.kind, "skip", "Nothing to do"),
                Err(e) => {
                    self.log(&s.kind, "err", e.to_string());
                    self.log("flow", "err", format!("Stopped at '{}'", s.kind));
                    return false;
                }
            }
        }
        self.log("flow", "done", "");
        true
    }

    async fn step(&self, s: &Step) -> Result<Option<String>> {
        let st = git::status(self.ws).await?;
        let protected = |b: &str| s.protected.iter().any(|p| p == b);
        match s.kind.as_str() {
            "branch" => {
                if !protected(&st.branch) {
                    return Ok(None);
                }
                let first = st.files.first().map(|f| Path::new(&f.path).file_stem().unwrap_or_default().to_string_lossy().to_string());
                let name = s
                    .pattern
                    .replace("{date}", &chrono::Local::now().format("%Y%m%d-%H%M").to_string())
                    .replace("{slug}", &slugify(&first.unwrap_or_else(|| "work".into())));
                let name = name.trim_matches(|c| c == '-' || c == '/').to_string();
                git::checkout(self.ws, &name, true).await?;
                Ok(Some(format!("Switched from {} to new branch {name}", st.branch)))
            }
            "stage" => {
                if !st.files.iter().any(|f| f.unstaged) {
                    return Ok(None);
                }
                git::stage(self.ws, &[]).await?;
                Ok(Some(format!("Staged {} files", st.files.len())))
            }
            "check" => {
                if s.command.trim().is_empty() {
                    return Ok(None);
                }
                let o = git::exec(self.ws, "sh", &["-c", &s.command], 900).await?;
                let all = format!("{}{}", o.stdout, o.stderr);
                let tail: String = all.trim().chars().rev().take(1500).collect::<Vec<_>>().into_iter().rev().collect();
                if !o.ok {
                    bail!("`{}` failed:\n{tail}", s.command);
                }
                Ok(Some(format!("`{}` passed", s.command)))
            }
            "commit" => {
                if !st.has_staged() {
                    return Ok(None);
                }
                if protected(&st.branch) && !s.allow_protected {
                    bail!("Refusing to commit directly to protected branch '{}'. Add a branch step first.", st.branch);
                }
                let (subject, body) = if s.ai {
                    match self.ai.commit_message(self.ws).await {
                        Ok(m) => m,
                        Err(e) => (format!("chore: checkpoint {}", chrono::Local::now().format("%Y-%m-%d %H:%M")), format!("(AI message unavailable: {e})")),
                    }
                } else {
                    (format!("chore: checkpoint {}", chrono::Local::now().format("%Y-%m-%d %H:%M")), String::new())
                };
                let hash = git::commit(self.ws, &subject, &body).await?;
                Ok(Some(format!("{hash} {subject}")))
            }
            "pull" => {
                if st.upstream.is_none() {
                    return Ok(None);
                }
                Ok(Some(git::pull(self.ws, s.rebase).await?))
            }
            "push" => {
                if protected(&st.branch) && !s.allow_protected {
                    bail!("Refusing to push to protected branch '{}'", st.branch);
                }
                if st.upstream.is_some() && st.ahead == 0 {
                    return Ok(None);
                }
                git::push(self.ws).await?;
                Ok(Some(format!("Pushed {}", st.branch)))
            }
            "pr" => {
                if protected(&st.branch) || st.branch == s.base {
                    return Ok(None);
                }
                if git::which("gh").is_none() {
                    bail!("GitHub CLI (gh) is not installed");
                }
                let open = git::exec(self.ws, "gh", &["pr", "view", "--json", "url", "--jq", ".url"], 30).await?;
                if open.ok && !open.stdout.trim().is_empty() {
                    return Ok(Some(format!("PR already open: {}", open.stdout.trim())));
                }
                let (title, body) = if s.ai { self.ai.pr_text(self.ws, &s.base).await.unwrap_or_default() } else { Default::default() };
                let mut args = vec!["pr", "create", "--base", s.base.as_str(), "--head", st.branch.as_str()];
                if title.is_empty() {
                    args.push("--fill");
                } else {
                    args.extend(["--title", title.as_str(), "--body", body.as_str()]);
                }
                if s.draft {
                    args.push("--draft");
                }
                let url = git::exec(self.ws, "gh", &args, 60).await?.check()?;
                Ok(Some(format!("Opened {}", url.trim())))
            }
            other => bail!("Unknown step '{other}'"),
        }
    }
}

// ───────────────────────────── autopilot ─────────────────────────────

/// Per-flow memory for time-based triggers.
#[derive(Default)]
pub struct Autopilot {
    last_run: HashMap<String, Instant>,
    /// on_change: fingerprint of the working tree and when it last changed.
    seen: HashMap<String, (String, Instant)>,
}

impl Autopilot {
    /// Flows whose interval / on_change trigger is due now.
    pub fn due(&mut self, flows: &[Flow], st: &Status) -> Vec<Flow> {
        let now = Instant::now();
        let mut out = vec![];
        for f in flows.iter().filter(|f| f.enabled) {
            match f.trigger.kind.as_str() {
                "interval" => {
                    let every = std::time::Duration::from_secs(f.trigger.minutes.max(1) * 60);
                    let last = *self.last_run.entry(f.id.clone()).or_insert(now);
                    if now.duration_since(last) >= every {
                        self.last_run.insert(f.id.clone(), now);
                        out.push(f.clone());
                    }
                }
                "on_change" => {
                    if !st.dirty() {
                        self.seen.remove(&f.id);
                        continue;
                    }
                    let fp = st.fingerprint();
                    let entry = self.seen.entry(f.id.clone()).or_insert((fp.clone(), now));
                    if entry.0 != fp {
                        *entry = (fp, now);
                    } else if now.duration_since(entry.1).as_secs() >= f.trigger.idle_secs.max(30) {
                        // Wait for the next change before firing again.
                        entry.1 = now + std::time::Duration::from_secs(365 * 24 * 3600);
                        out.push(f.clone());
                    }
                }
                _ => {}
            }
        }
        out
    }
}
