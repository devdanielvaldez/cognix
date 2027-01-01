use crate::config::{home, Config};
use crate::events::{Emitter, Event};
use crate::ollama::{ChatRequest, Delta, FunctionCall, Message, Ollama, ToolCall};
use crate::rag::RagStore;
use crate::skills::{self, AgentTemplate, Skill};
use crate::tools;
use anyhow::{bail, Result};
use futures_util::future::BoxFuture;
use regex::Regex;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;

#[derive(Default)]
pub struct Approvals {
    pending: Mutex<HashMap<String, oneshot::Sender<bool>>>,
    pub always: Mutex<HashSet<String>>,
}

impl Approvals {
    pub async fn request(&self, ctx: &Ctx, agent_id: &str, tool: &str, args: &Value, reason: String) -> bool {
        let id = uuid::Uuid::new_v4().to_string();
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id.clone(), tx);
        (ctx.emit)(Event::Approval { id, agent_id: agent_id.into(), tool: tool.into(), args: args.clone(), reason });
        rx.await.unwrap_or(false)
    }

    /// decision: "allow" | "deny" | "always"
    pub fn respond(&self, id: &str, decision: &str, tool: Option<&str>) {
        if decision == "always" {
            if let Some(t) = tool {
                self.always.lock().unwrap().insert(t.to_string());
            }
        }
        if let Some(tx) = self.pending.lock().unwrap().remove(id) {
            let _ = tx.send(decision != "deny");
        }
    }

    pub fn deny_all(&self) {
        for (_, tx) in self.pending.lock().unwrap().drain() {
            let _ = tx.send(false);
        }
    }
}

/// Shared state for one user turn, cloned into every agent of the turn.
pub struct Ctx {
    pub ollama: Ollama,
    pub emit: Emitter,
    pub workspace: PathBuf,
    pub config: Config,
    pub cancel: Arc<AtomicBool>,
    pub approvals: Arc<Approvals>,
    pub skills: Arc<Vec<Skill>>,
    pub templates: Arc<Vec<AgentTemplate>>,
    pub rag: Arc<RagStore>,
    pub turn_id: String,
    /// Original contents of files touched this turn (None = file did not exist), for undo.
    pub turn_files: Mutex<Vec<(PathBuf, Option<String>)>>,
    /// The primary agent's conversation after its last finished step, kept so a stopped turn can
    /// be continued where it left off.
    pub partial: Mutex<Vec<Message>>,
    /// A Swarm's plan and the results of its finished steps, for the same purpose.
    pub swarm: Mutex<Option<(crate::orchestrator::Plan, HashMap<String, String>)>>,
}

impl Ctx {
    pub fn checkpoint(&self, path: &Path, before: Option<String>) {
        let mut files = self.turn_files.lock().unwrap();
        if !files.iter().any(|(p, _)| p == path) {
            files.push((path.to_path_buf(), before));
        }
    }

    pub fn options(&self, temperature: Option<f32>) -> Value {
        json!({ "num_ctx": self.config.num_ctx, "temperature": temperature.unwrap_or(self.config.temperature) })
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

#[derive(Clone, Debug)]
pub struct AgentSpec {
    pub id: String,
    pub name: String,
    pub role: String,
    pub model: String,
    pub system_extra: String,
    pub task: String,
    pub tools: Option<Vec<String>>,
    pub depth: usize,
    pub parent: Option<String>,
    pub primary: bool,
}

pub struct AgentOutput {
    pub text: String,
    pub messages: Vec<Message>,
}

fn tool_names(ctx: &Ctx, spec: &AgentSpec) -> Vec<String> {
    let mut names: Vec<String> = match &spec.tools {
        Some(t) => t.clone(),
        None => tools::ALL.iter().map(|s| s.to_string()).collect(),
    };
    if ctx.config.permission_mode == "plan" {
        names.retain(|n| !tools::MUTATING.contains(&n.as_str()));
    }
    if spec.depth >= ctx.config.max_depth {
        names.retain(|n| n != "spawn_agent");
    }
    if !ctx.config.claude_code {
        names.retain(|n| n != "claude_code");
    }
    names
}

/// Skills and agent templates that match this task. Kept out of the system prompt (appended to the
/// task message instead) so the system prompt stays byte-identical across turns and Ollama can reuse
/// its KV cache — on CPU, re-reading a 2k-token prompt costs minutes.
fn task_hints(ctx: &Ctx, spec: &AgentSpec, names: &[String]) -> String {
    let mut p = String::new();
    if names.iter().any(|n| n == "use_skill") && !ctx.skills.is_empty() {
        let rel = skills::rank(&ctx.skills, &spec.task, 8, |s| (s.name.clone(), s.description.clone()));
        if !rel.is_empty() {
            p.push_str("Skills that may apply (load with use_skill before starting):\n");
            for s in rel {
                p.push_str(&format!("- {}: {}\n", s.name, clip(&s.description, 200)));
            }
        }
    }
    if names.iter().any(|n| n == "spawn_agent") && !ctx.templates.is_empty() {
        let rel = skills::rank(&ctx.templates, &spec.task, 5, |t| (t.name.clone(), t.description.clone()));
        if !rel.is_empty() {
            p.push_str("Agent templates you can pass to spawn_agent(template=...):\n");
            for t in rel {
                p.push_str(&format!("- {}: {}\n", t.name, clip(&t.description, 160)));
            }
        }
    }
    p
}

pub fn project_memory(ws: &Path) -> String {
    let mut out = String::new();
    if let Ok(g) = std::fs::read_to_string(home().join("COGNIX.md")) {
        out.push_str(&format!("# User memory (~/.cognix/COGNIX.md)\n{}\n\n", clip(&g, 3000)));
    }
    for f in ["COGNIX.md", "CLAUDE.md", "AGENTS.md"] {
        if let Ok(t) = std::fs::read_to_string(ws.join(f)) {
            out.push_str(&format!("# Project instructions ({f})\n{}\n\n", clip(&t, 6000)));
        }
    }
    out
}

/// One streamed chat call with live telemetry: announce the request (load + prompt reading happen
/// before the first token, which on CPU can take minutes), forward tokens, then report timings.
pub(crate) async fn stream(ctx: &Ctx, spec: &AgentSpec, messages: &[Message], tools: Option<&[Value]>, think: Option<Value>) -> Result<crate::ollama::ChatResult> {
    stream_with(ctx, spec, messages, tools, think, ctx.options(None)).await
}

/// Like `stream`, with explicit Ollama options (e.g. a num_predict cap).
pub(crate) async fn stream_with(ctx: &Ctx, spec: &AgentSpec, messages: &[Message], tools: Option<&[Value]>, think: Option<Value>, options: Value) -> Result<crate::ollama::ChatResult> {
    let chars: usize = messages.iter().map(|m| m.content.len() + m.tool_calls.len() * 80).sum::<usize>()
        + tools.map(|t| t.iter().map(|v| v.to_string().len()).sum()).unwrap_or(0);
    (ctx.emit)(Event::Request {
        agent_id: spec.id.clone(),
        model: spec.model.clone(),
        loaded: ctx.ollama.is_loaded(&spec.model).await,
        prompt_tokens_est: (chars / 4) as u64,
    });
    let emit = ctx.emit.clone();
    let id = spec.id.clone();
    let r = ctx
        .ollama
        .chat_stream(
            ChatRequest {
                model: &spec.model,
                messages,
                tools,
                format: None,
                think,
                options,
                keep_alive: &ctx.config.keep_alive,
            },
            &ctx.cancel,
            |d| match d {
                Delta::Content(t) => emit(Event::Token { agent_id: id.clone(), text: t.into() }),
                Delta::Thinking(t) => emit(Event::Thinking { agent_id: id.clone(), text: t.into() }),
            },
        )
        .await?;
    (ctx.emit)(Event::Stats {
        agent_id: spec.id.clone(),
        model: spec.model.clone(),
        prompt_tokens: r.prompt_tokens,
        output_tokens: r.output_tokens,
        tokens_per_sec: r.tokens_per_sec(),
        prompt_secs: r.prompt_eval_ns as f64 / 1e9,
        load_secs: r.load_ns as f64 / 1e9,
    });
    Ok(r)
}

/// Streamed structured call (JSON schema): reasoning shows as Thinking, the JSON itself only in the
/// raw stream. Used where a blocking call would leave the UI silent for minutes on CPU.
pub async fn stream_json(ctx: &Ctx, agent_id: &str, model: &str, messages: &[Message], schema: Value, temperature: f32) -> Result<Value> {
    let caps = ctx.ollama.capabilities(model).await;
    let think = ctx.config.think(model, &caps);
    let chars: usize = messages.iter().map(|m| m.content.len()).sum();
    (ctx.emit)(Event::Request {
        agent_id: agent_id.into(),
        model: model.into(),
        loaded: ctx.ollama.is_loaded(model).await,
        prompt_tokens_est: (chars / 4) as u64,
    });
    let emit = ctx.emit.clone();
    let id = agent_id.to_string();
    let r = ctx
        .ollama
        .chat_stream(
            ChatRequest {
                model,
                messages,
                tools: None,
                format: Some(schema),
                think,
                options: ctx.options(Some(temperature)),
                keep_alive: &ctx.config.keep_alive,
            },
            &ctx.cancel,
            |d| match d {
                Delta::Content(t) => emit(Event::Raw { agent_id: id.clone(), text: t.into() }),
                Delta::Thinking(t) => emit(Event::Thinking { agent_id: id.clone(), text: t.into() }),
            },
        )
        .await?;
    (ctx.emit)(Event::Stats {
        agent_id: agent_id.into(),
        model: model.into(),
        prompt_tokens: r.prompt_tokens,
        output_tokens: r.output_tokens,
        tokens_per_sec: r.tokens_per_sec(),
        prompt_secs: r.prompt_eval_ns as f64 / 1e9,
        load_secs: r.load_ns as f64 / 1e9,
    });
    crate::ollama::parse_json_loose(&r.message.content).ok_or_else(|| anyhow::anyhow!("model did not return valid JSON"))
}

pub fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n).collect::<String>())
    }
}

fn system_prompt(ctx: &Ctx, spec: &AgentSpec, names: &[String], native_tools: bool) -> String {
    let mut p = format!(
        "You are {name}{role}. You are part of Cognix, a local-first autonomous software agent running entirely on the user's machine through Ollama.\n\n\
         # Environment\n- Working directory: {ws}\n- OS: {os}\n- Date: {date}\n\n\
         # How you work\n\
         - Act, don't just describe: use tools to inspect, change and verify. Read files before editing them; prefer edit_file for targeted changes.\n\
         - For multi-step work, keep a task list with todo_write and update statuses as you go.\n\
         - After changes, verify them (build, tests, or re-reading) with bash when possible.\n\
         - Reply in the user's language. Be concise; finish with a short summary of what you did and anything left open.\n",
        name = spec.name,
        role = if spec.role.is_empty() { String::new() } else { format!(", {}", spec.role) },
        ws = ctx.workspace.display(),
        os = std::env::consts::OS,
        date = chrono::Local::now().format("%Y-%m-%d"),
    );
    p.push_str(ctx.config.effort_hint());
    if names.iter().any(|n| n == "spawn_agent") {
        p.push_str("- For large tasks, split the work: design specialized sub-agents with spawn_agent (you write their role, instructions and a self-contained task). Give each one all the context it needs; they cannot see this conversation.\n");
    }
    if names.iter().any(|n| n == "rag_search") && !ctx.rag.list().is_empty() {
        let cols: Vec<String> = ctx.rag.list().into_iter().map(|c| c.name).collect();
        p.push_str(&format!("- The user has a local knowledge base ({}); use rag_search when the task concerns their documents and cite sources.\n", cols.join(", ")));
    }
    if names.iter().any(|n| n == "claude_code") {
        p.push_str("- You can escalate to Claude Code with claude_code when you are stuck (e.g. two failed attempts at the same problem) or the task clearly needs stronger reasoning. Verify its work afterwards like any other change.\n");
    }
    if ctx.config.permission_mode == "plan" {
        p.push_str("- PLAN MODE: you may only read and analyze. Produce a concrete, step-by-step implementation plan instead of changing files.\n");
    }
    if spec.parent.is_some() {
        p.push_str("- You are a sub-agent. Complete your task autonomously, then reply with a focused report (findings, files changed, results) for the agent that delegated it.\n");
    }
    if !spec.system_extra.trim().is_empty() {
        p.push_str(&format!("\n# Your instructions\n{}\n", spec.system_extra.trim()));
    }

    if names.iter().any(|n| n == "use_skill") && !ctx.skills.is_empty() {
        p.push_str(&format!("- {} skills are installed; use search_skills to find one and use_skill to load it.\n", ctx.skills.len()));
    }
    if spec.depth == 0 {
        let mem = project_memory(&ctx.workspace);
        if !mem.is_empty() {
            p.push('\n');
            p.push_str(&mem);
        }
    }
    if !native_tools && !names.is_empty() {
        p.push_str("\n# Tool calling\nThis model has no native tool API. To call a tool, output exactly:\n<tool_call>{\"name\": \"tool_name\", \"arguments\": {...}}</tool_call>\nYou may emit several. Then STOP and wait: results arrive in the next message. When finished, answer without any tool_call.\n\nAvailable tools:\n");
        for s in tools::specs(names) {
            p.push_str(&format!("{}\n", s["function"]));
        }
    }
    p
}

/// Recover tool calls that models print as text (`<tool_call>` tags, fenced or bare JSON). Models
/// with a native tool API still do this (qwen2.5-coder answers with a ```json call), so for them a
/// JSON call counts only when it is essentially the whole reply, not an example inside prose.
pub fn parse_inline_calls(content: &str, native: bool) -> Vec<ToolCall> {
    let tag = Regex::new(r"(?s)<tool_call>\s*(.*?)\s*</tool_call>").unwrap();
    let mut raw: Vec<String> = tag.captures_iter(content).map(|c| c[1].to_string()).collect();
    if raw.is_empty() {
        let fence = Regex::new(r"(?s)```(?:json|tool_call|tool)?\s*(\{.*?\})\s*```").unwrap();
        raw = fence.captures_iter(content).map(|c| c[1].to_string()).collect();
        let mut rest = fence.replace_all(content, "").into_owned();
        if raw.is_empty() && content.contains("\"name\"") {
            if let (Some(a), Some(b)) = (content.find('{'), content.rfind('}')) {
                raw.push(content[a..=b].to_string());
                rest = format!("{}{}", &content[..a], &content[b + 1..]);
            }
        }
        if native && rest.trim().chars().count() > 300 {
            return vec![];
        }
    }
    raw.iter()
        .filter_map(|r| crate::ollama::parse_json_loose(r))
        .filter_map(|v| {
            let name = v["name"].as_str()?.to_string();
            if !tools::ALL.contains(&name.as_str()) {
                return None;
            }
            let mut args = v.get("arguments").or_else(|| v.get("parameters")).cloned()?;
            if let Some(s) = args.as_str() {
                args = serde_json::from_str(s).unwrap_or(json!({}));
            }
            Some(ToolCall { function: FunctionCall { name, arguments: args } })
        })
        .collect()
}

/// A reply that shows code instead of applying it: a sizeable code block from an agent that could
/// have written files but never did.
fn shows_unapplied_code(content: &str) -> bool {
    Regex::new(r"(?s)```[^\n]*\n(.*?)```").unwrap().captures_iter(content).any(|c| c[1].lines().count() >= 6)
}

/// Keep the conversation inside the context window by eliding old, bulky tool outputs.
fn compact(messages: &mut [Message], budget_chars: usize) {
    let total = |m: &[Message]| m.iter().map(|x| x.content.len()).sum::<usize>();
    let n = messages.len();
    let mut i = 1;
    while total(messages) > budget_chars && i + 6 < n {
        let m = &mut messages[i];
        if (m.role == "tool" || m.content.starts_with("[tool result")) && m.content.len() > 800 {
            let head: String = m.content.chars().take(400).collect();
            m.content = format!("{head}\n… [older tool output elided to save context]");
        }
        i += 1;
    }
}

pub fn run_agent(ctx: Arc<Ctx>, spec: AgentSpec, history: Vec<Message>) -> BoxFuture<'static, Result<AgentOutput>> {
    Box::pin(async move {
        let emit = ctx.emit.clone();
        emit(Event::AgentStart {
            turn_id: ctx.turn_id.clone(),
            agent_id: spec.id.clone(),
            parent_id: spec.parent.clone(),
            name: spec.name.clone(),
            role: spec.role.clone(),
            model: spec.model.clone(),
            task: clip(&spec.task, 600),
            primary: spec.primary,
        });
        let result = agent_loop(&ctx, &spec, history).await;
        match &result {
            Ok(o) => emit(Event::AgentEnd { agent_id: spec.id.clone(), ok: true, summary: clip(&o.text, 400) }),
            Err(e) => emit(Event::AgentEnd { agent_id: spec.id.clone(), ok: false, summary: e.to_string() }),
        }
        result
    })
}

/// Load the model and pre-read the prompt prefix (system + tools + history) that the next turn will
/// start with, so Ollama's KV cache already holds it when the user hits Enter.
pub async fn warm(ctx: &Ctx, spec: &AgentSpec, history: Vec<Message>) -> Result<()> {
    if spec.model.is_empty() {
        return Ok(());
    }
    let caps = ctx.ollama.capabilities(&spec.model).await;
    let native = caps.iter().any(|c| c == "tools");
    let think = ctx.config.think(&spec.model, &caps);
    let names = tool_names(ctx, spec);
    let tool_specs = tools::specs(&names);
    let mut messages = vec![Message::system(system_prompt(ctx, spec, &names, native))];
    messages.extend(history);
    // Ollama renders the prompt differently when it doesn't end in a user turn, which breaks the
    // shared prefix; a placeholder user message keeps everything before it identical to the real turn.
    messages.push(Message::user("."));
    let mut options = ctx.options(None);
    options["num_predict"] = json!(1);
    ctx.ollama
        .chat_stream(
            ChatRequest {
                model: &spec.model,
                messages: &messages,
                tools: if native { Some(tool_specs.as_slice()) } else { None },
                format: None,
                think,
                options,
                keep_alive: &ctx.config.keep_alive,
            },
            &ctx.cancel,
            |_| {},
        )
        .await?;
    Ok(())
}

async fn agent_loop(ctx: &Arc<Ctx>, spec: &AgentSpec, history: Vec<Message>) -> Result<AgentOutput> {
    if spec.model.is_empty() {
        bail!("No model assigned. Open Models, pull a model and assign roles.");
    }
    let caps = ctx.ollama.capabilities(&spec.model).await;
    let native = caps.iter().any(|c| c == "tools");
    let think = ctx.config.think(&spec.model, &caps);
    let names = tool_names(ctx, spec);
    let tool_specs = tools::specs(&names);

    let mut messages = vec![Message::system(system_prompt(ctx, spec, &names, native))];
    messages.extend(history);
    let hints = task_hints(ctx, spec, &names);
    if let Some(m) = messages.iter_mut().rev().find(|m| m.role == "user").filter(|_| !hints.is_empty()) {
        m.content.push_str(&format!("\n\n<hints>\n{}</hints>", hints));
    }
    let budget = (ctx.config.num_ctx as usize).saturating_mul(3);
    let can_write = names.iter().any(|n| n == "write_file" || n == "edit_file");
    let mut wrote = false;
    let mut nudged = false;

    for step in 0..ctx.config.steps() {
        if ctx.cancelled() {
            bail!("cancelled");
        }
        if spec.primary && spec.depth == 0 {
            *ctx.partial.lock().unwrap() = messages[1..].to_vec();
        }
        compact(&mut messages, budget);
        let final_round = step + 1 == ctx.config.steps();
        if final_round {
            messages.push(Message::user("You've reached the step limit. Stop using tools and give your final answer/report now."));
        }
        let tools = if native && !final_round { Some(tool_specs.as_slice()) } else { None };
        let res = stream(ctx, spec, &messages, tools, think.clone()).await?;

        let mut msg = res.message;
        if msg.tool_calls.is_empty() && !final_round && !names.is_empty() {
            msg.tool_calls = parse_inline_calls(&msg.content, native);
        }
        msg.thinking = None; // don't feed reasoning back; it wastes context
        let calls = msg.tool_calls.clone();
        // Small local models often paste the code into the reply and stop. Like Claude Code, the
        // work belongs in the files: ask once for the changes to be applied with tools.
        if calls.is_empty() && can_write && !wrote && !nudged && !final_round && shows_unapplied_code(&msg.content) {
            nudged = true;
            messages.push(msg);
            messages.push(Message::user(
                "You showed code but did not change any file. If the task needs files created or changed, do it now with write_file (new files, full content) or edit_file, then verify with bash. If no file changes are needed, give your final answer again.",
            ));
            continue;
        }
        if calls.is_empty() {
            let text = msg.content.clone();
            messages.push(msg);
            messages.remove(0);
            return Ok(AgentOutput { text, messages });
        }
        if !native {
            msg.tool_calls.clear();
        }
        messages.push(msg);

        for call in calls {
            if ctx.cancelled() {
                bail!("cancelled");
            }
            let call_id = uuid::Uuid::new_v4().to_string();
            let name = call.function.name.clone();
            let args = call.function.arguments.clone();
            (ctx.emit)(Event::ToolCall { agent_id: spec.id.clone(), call_id: call_id.clone(), name: name.clone(), args: args.clone() });
            wrote |= tools::MUTATING.contains(&name.as_str());
            let out = if names.contains(&name) {
                tools::execute(ctx, spec, &name, &args).await
            } else {
                tools::ToolOut { ok: false, content: format!("Tool '{name}' is not available to you."), diff: None }
            };
            (ctx.emit)(Event::ToolResult {
                agent_id: spec.id.clone(),
                call_id,
                ok: out.ok,
                output: clip(&out.content, 8000),
                diff: out.diff,
            });
            if native {
                messages.push(Message::tool(&name, out.content));
            } else {
                messages.push(Message::user(format!("[tool result: {name}]\n{}", out.content)));
            }
        }
    }
    bail!("step limit reached")
}

/// Single streamed completion without tools (synthesis, judging, council answers).
pub async fn complete(ctx: &Arc<Ctx>, spec: &AgentSpec, messages: Vec<Message>) -> Result<String> {
    (ctx.emit)(Event::AgentStart {
        turn_id: ctx.turn_id.clone(),
        agent_id: spec.id.clone(),
        parent_id: spec.parent.clone(),
        name: spec.name.clone(),
        role: spec.role.clone(),
        model: spec.model.clone(),
        task: clip(&spec.task, 600),
        primary: spec.primary,
    });
    let caps = ctx.ollama.capabilities(&spec.model).await;
    let think = ctx.config.think(&spec.model, &caps);
    let res = stream(ctx, spec, &messages, None, think).await;
    match res {
        Ok(r) => {
            (ctx.emit)(Event::AgentEnd { agent_id: spec.id.clone(), ok: true, summary: clip(&r.message.content, 400) });
            Ok(r.message.content)
        }
        Err(e) => {
            (ctx.emit)(Event::AgentEnd { agent_id: spec.id.clone(), ok: false, summary: e.to_string() });
            Err(e)
        }
    }
}
