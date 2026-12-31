use serde::Serialize;
use serde_json::Value;
use std::sync::Arc;

/// Everything the engine reports to the UI flows through this enum.
/// The core never depends on Tauri directly; it only sees an `Emitter`.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    TurnStart { session_id: String, turn_id: String, mode: String },
    AgentStart {
        turn_id: String,
        agent_id: String,
        parent_id: Option<String>,
        name: String,
        role: String,
        model: String,
        task: String,
        primary: bool,
    },
    Token { agent_id: String, text: String },
    /// Model output that is data, not prose (e.g. a JSON plan): shown in the raw stream only.
    Raw { agent_id: String, text: String },
    Thinking { agent_id: String, text: String },
    ToolCall { agent_id: String, call_id: String, name: String, args: Value },
    ToolResult {
        agent_id: String,
        call_id: String,
        ok: bool,
        output: String,
        diff: Option<String>,
    },
    AgentEnd { agent_id: String, ok: bool, summary: String },
    /// A chat request was sent to Ollama; nothing streams until the model is loaded and the prompt is read.
    Request { agent_id: String, model: String, loaded: bool, prompt_tokens_est: u64 },
    Stats {
        agent_id: String,
        model: String,
        prompt_tokens: u64,
        output_tokens: u64,
        tokens_per_sec: f64,
        prompt_secs: f64,
        load_secs: f64,
    },
    Todos { agent_id: String, todos: Value },
    Plan { agent_id: String, plan: Value },
    StepStatus { step_id: String, status: String, agent_id: Option<String> },
    Phase { turn_id: String, phase: String, detail: String },
    Approval { id: String, agent_id: String, tool: String, args: Value, reason: String },
    TurnEnd { session_id: String, turn_id: String, ok: bool, error: Option<String> },
    PullProgress { model: String, status: String, completed: u64, total: u64 },
    RagProgress { collection: String, done: usize, total: usize, current: String, finished: bool },
    /// One step of a git flow run (start / running / ok / skip / err / done).
    GitLog { run_id: String, flow: String, step: String, status: String, detail: String, at: String },
    /// Remote watch activity for a project (uptodate / incoming / pulled / pending / error).
    GitWatch { root: String, project: String, kind: String, count: u32, detail: String },
    /// The config was changed outside the UI (e.g. from the tray menu).
    ConfigChanged { config: Value },
    ForgeLog { job: String, line: String, finished: bool, ok: bool },
}

pub type Emitter = Arc<dyn Fn(Event) + Send + Sync>;
