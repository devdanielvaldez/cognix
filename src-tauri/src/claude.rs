//! Escalation to Claude Code: the local agent can hand a hard task to the `claude` CLI (headless `-p`).
//! This leaves the machine, so it is opt-in (config.claude_code) and shows up as a normal tool call.

use crate::config::Config;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};

/// GUI apps on macOS get a minimal PATH, so also look in the usual install locations.
pub fn binary(cfg: &Config) -> Option<PathBuf> {
    let p = PathBuf::from(&cfg.claude_path);
    if p.is_absolute() {
        return p.is_file().then_some(p);
    }
    let home = dirs::home_dir().unwrap_or_default();
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|v| std::env::split_paths(&v).collect()).unwrap_or_default();
    dirs.extend([
        home.join(".claude/local"),
        home.join(".local/bin"),
        home.join(".npm-global/bin"),
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ]);
    dirs.into_iter().map(|d| d.join(&cfg.claude_path)).find(|c| c.is_file())
}

pub async fn version(cfg: &Config) -> Option<String> {
    let bin = binary(cfg)?;
    let out = tokio::process::Command::new(bin).arg("--version").stdin(Stdio::null()).output().await.ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[derive(serde::Serialize, Clone, Debug)]
pub struct Limit {
    pub label: String,
    pub used_pct: u32,
    pub resets: String,
}

#[derive(serde::Serialize, Clone, Debug, Default)]
pub struct Usage {
    pub logged_in: bool,
    pub plan: String,
    pub email: String,
    pub auth_method: String,
    pub limits: Vec<Limit>,
    /// The rest of Claude Code's /usage report (what's driving usage, tips).
    pub details: String,
    pub error: Option<String>,
}

async fn run_cli(cfg: &Config, args: &[&str]) -> anyhow::Result<String> {
    let bin = binary(cfg).ok_or_else(|| anyhow::anyhow!("Claude Code CLI not found"))?;
    let out = tokio::process::Command::new(bin)
        .args(args)
        .current_dir(crate::config::home())
        .stdin(Stdio::null())
        .env_remove("CLAUDECODE")
        .env_remove("CLAUDE_CODE_ENTRYPOINT")
        .kill_on_drop(true)
        .output();
    let o = tokio::time::timeout(Duration::from_secs(60), out).await.map_err(|_| anyhow::anyhow!("Claude Code did not respond"))??;
    if !o.status.success() {
        anyhow::bail!("{}", String::from_utf8_lossy(&o.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&o.stdout).to_string())
}

/// Plan limits from Claude Code's own `/usage` report. It runs locally in the CLI: no model call, no cost.
pub async fn usage(cfg: &Config) -> Usage {
    let mut u = Usage::default();
    match run_cli(cfg, &["auth", "status", "--json"]).await.map(|t| serde_json::from_str::<Value>(&t)) {
        Ok(Ok(v)) => {
            u.logged_in = v["loggedIn"].as_bool().unwrap_or(false);
            u.plan = v["subscriptionType"].as_str().unwrap_or("").to_string();
            u.email = v["email"].as_str().unwrap_or("").to_string();
            u.auth_method = v["authMethod"].as_str().unwrap_or("").to_string();
        }
        Ok(Err(e)) => u.error = Some(e.to_string()),
        Err(e) => {
            u.error = Some(e.to_string());
            return u;
        }
    }
    if !u.logged_in {
        return u;
    }
    let report = match run_cli(cfg, &["-p", "/usage", "--output-format", "json"]).await.map(|t| serde_json::from_str::<Value>(&t)) {
        Ok(Ok(v)) => v["result"].as_str().unwrap_or("").to_string(),
        Ok(Err(e)) => return Usage { error: Some(e.to_string()), ..u },
        Err(e) => return Usage { error: Some(e.to_string()), ..u },
    };
    let re = regex::Regex::new(r"^(.+?):\s*(\d+)%\s*used(?:\s*·\s*resets\s*(.+))?$").unwrap();
    let mut rest = vec![];
    for line in report.lines() {
        match re.captures(line.trim()) {
            Some(c) => u.limits.push(Limit {
                label: c[1].trim().to_string(),
                used_pct: c[2].parse().unwrap_or(0),
                resets: c.get(3).map(|m| m.as_str().trim().to_string()).unwrap_or_default(),
            }),
            None => rest.push(line),
        }
    }
    u.details = rest.join("\n").trim().to_string();
    u
}

pub struct Outcome {
    pub ok: bool,
    /// Its final message alone.
    pub answer: String,
    /// The answer with the list of actions taken and a cost footer.
    pub report: String,
}

/// Run one headless Claude Code session in `ws` and return its final answer plus a log of what it did.
/// `progress` gets a one-line description of each action as it happens.
pub async fn run(cfg: &Config, ws: &Path, task: &str, allow_edits: bool, progress: &(dyn Fn(String) + Send + Sync)) -> anyhow::Result<Outcome> {
    let bin = binary(cfg).ok_or_else(|| anyhow::anyhow!("Claude Code CLI not found ('{}'). Install it or set its path in Settings.", cfg.claude_path))?;
    let mut cmd = tokio::process::Command::new(bin);
    cmd.arg("-p")
        .arg(task)
        .args(["--output-format", "stream-json", "--verbose"])
        .args(["--permission-mode", if allow_edits { "acceptEdits" } else { "plan" }])
        .args(["--append-system-prompt", "You were called by Cognix, a local agent, to help with a task it could not finish alone. Work autonomously and end with a concise report: what you found, files changed, and how to verify."])
        .current_dir(ws)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // Allow running from inside another Claude Code session (e.g. during development).
        .env_remove("CLAUDECODE")
        .env_remove("CLAUDE_CODE_ENTRYPOINT")
        .kill_on_drop(true);
    if !cfg.claude_model.trim().is_empty() {
        cmd.args(["--model", cfg.claude_model.trim()]);
    }
    if ["low", "medium", "high", "xhigh", "max"].contains(&cfg.effort.as_str()) {
        cmd.args(["--effort", cfg.effort.as_str()]);
    }
    if cfg.claude_budget_usd > 0.0 {
        cmd.args(["--max-budget-usd", &cfg.claude_budget_usd.to_string()]);
    }
    let mut child = cmd.spawn()?;
    let stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();

    let read = async {
        let mut lines = BufReader::new(stdout).lines();
        let mut actions: Vec<String> = vec![];
        let mut text = String::new();
        let mut result: Option<Value> = None;
        while let Some(line) = lines.next_line().await? {
            let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
            match v["type"].as_str() {
                Some("assistant") => {
                    for c in v["message"]["content"].as_array().into_iter().flatten() {
                        match c["type"].as_str() {
                            Some("tool_use") => {
                                let a = describe(&c["name"], &c["input"]);
                                progress(a.clone());
                                actions.push(a);
                            }
                            Some("text") => text = c["text"].as_str().unwrap_or("").to_string(),
                            _ => {}
                        }
                    }
                }
                Some("result") => result = Some(v),
                _ => {}
            }
        }
        anyhow::Ok((actions, text, result))
    };
    let secs = cfg.claude_timeout_secs.max(60);
    let (actions, text, result) = tokio::time::timeout(Duration::from_secs(secs), read)
        .await
        .map_err(|_| anyhow::anyhow!("Claude Code timed out after {secs}s"))??;
    let status = child.wait().await?;

    let Some(r) = result else {
        let mut err = String::new();
        tokio::io::AsyncReadExt::read_to_string(&mut stderr, &mut err).await.ok();
        anyhow::bail!("Claude Code exited ({status}) without a result. {}", err.trim());
    };
    // A declined request is not a success: callers fall back to the local models.
    let ok = !r["is_error"].as_bool().unwrap_or(false) && r["stop_reason"].as_str() != Some("refusal");
    let answer = r["result"].as_str().filter(|s| !s.is_empty()).unwrap_or(&text);
    let mut report = String::new();
    if !actions.is_empty() {
        report.push_str("Actions taken by Claude Code:\n");
        for a in actions.iter().take(60) {
            report.push_str(&format!("- {a}\n"));
        }
        report.push('\n');
    }
    report.push_str(answer);
    let cost = r["total_cost_usd"].as_f64().map(|c| format!(" · ${c:.3}")).unwrap_or_default();
    report.push_str(&format!("\n\n[claude code · {} turns · {:.0}s{cost}]", r["num_turns"].as_u64().unwrap_or(0), r["duration_ms"].as_f64().unwrap_or(0.0) / 1000.0));
    Ok(Outcome { ok, answer: answer.to_string(), report })
}

fn describe(name: &Value, input: &Value) -> String {
    let name = name.as_str().unwrap_or("?");
    let arg = ["file_path", "path", "command", "pattern", "url", "description"]
        .iter()
        .find_map(|k| input[*k].as_str())
        .unwrap_or("");
    let arg: String = arg.chars().take(140).collect();
    if arg.is_empty() { name.to_string() } else { format!("{name} {arg}") }
}

#[cfg(test)]
mod tests {
    // Calls the real CLI (uses the account's quota): cargo test claude_smoke -- --ignored
    // Reads plan limits through the local /usage command (no model call): cargo test claude_usage -- --ignored --nocapture
    #[tokio::test]
    #[ignore]
    async fn claude_usage_reads_limits() {
        let u = super::usage(&crate::config::Config::default()).await;
        println!("{u:#?}");
        assert!(u.error.is_none() && u.logged_in && !u.limits.is_empty());
    }

    #[tokio::test]
    #[ignore]
    async fn claude_smoke() {
        let cfg = crate::config::Config::default();
        let ws = std::env::var("COGNIX_TEST_WS").map(std::path::PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
        let r = super::run(&cfg, &ws, "List the files in this directory and say in one sentence what the Python code does. Do not edit anything.", false, &|_| {}).await.unwrap();
        println!("{}", r.report);
        assert!(r.ok);
    }
}
