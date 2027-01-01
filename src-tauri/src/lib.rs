mod agent;
mod catalog;
mod claude;
mod config;
mod digest;
mod docs;
mod events;
mod forge;
mod git;
mod gitflow;
mod watch;
mod ollama;
mod orchestrator;
mod rag;
mod skills;
mod llamacpp;
mod tools;
mod tray;

use agent::{AgentSpec, Approvals, Ctx};
use config::{home, Config};
use events::{Emitter, Event};
use ollama::{Message, Ollama};
use rag::RagStore;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use tauri::{Emitter as _, Manager, State};

type Files = Vec<(PathBuf, Option<String>)>;

#[derive(Default)]
pub struct AppState {
    config: RwLock<Config>,
    histories: Mutex<HashMap<String, Vec<Message>>>,
    undo: Mutex<HashMap<String, Vec<Files>>>,
    cancel: Mutex<Arc<AtomicBool>>,
    approvals: Arc<Approvals>,
    rag: Arc<RagStore>,
    emit: OnceLock<Emitter>,
    warming: AtomicBool,
    /// An agent turn is running; the git autopilot waits so it never commits half-done work.
    turn_running: AtomicBool,
    /// One git flow at a time.
    git_lock: tokio::sync::Mutex<()>,
    autopilot: tokio::sync::Mutex<gitflow::Autopilot>,
    /// Remote watch bookkeeping per repository root.
    watched: Mutex<HashMap<String, WatchState>>,
}

#[derive(Default, Clone)]
struct WatchState {
    last: Option<std::time::Instant>,
    last_check: Option<String>,
    last_error: Option<String>,
    incoming: u32,
}

impl AppState {
    fn cfg(&self) -> Config {
        self.config.read().unwrap().clone()
    }
    fn ollama(&self) -> Ollama {
        Ollama::for_config(&self.cfg())
    }
    fn emitter(&self) -> Emitter {
        self.emit.get().cloned().unwrap_or_else(|| Arc::new(|_| {}))
    }
    fn workspace(&self) -> PathBuf {
        self.cfg().workspace.map(PathBuf::from).unwrap_or_else(|| dirs::home_dir().unwrap_or_default())
    }
}

type S<'a> = State<'a, Arc<AppState>>;
type R<T> = Result<T, String>;

fn err<T>(r: anyhow::Result<T>) -> R<T> {
    r.map_err(|e| e.to_string())
}

// ───────────────────────────── turns ─────────────────────────────

fn make_ctx(st: &AppState, turn_id: &str, emit: Emitter, cancel: Arc<AtomicBool>) -> Arc<Ctx> {
    let cfg = st.cfg();
    let ws = st.workspace();
    Arc::new(Ctx {
        ollama: Ollama::for_config(&cfg),
        emit,
        skills: skills::cached(Some(&ws)).0,
        templates: skills::cached(Some(&ws)).1,
        workspace: ws,
        rag: st.rag.clone(),
        config: cfg,
        cancel,
        approvals: st.approvals.clone(),
        turn_id: turn_id.into(),
        turn_files: Mutex::new(vec![]),
        partial: Mutex::new(vec![]),
        swarm: Mutex::new(None),
    })
}

/// What a stopped turn left behind, kept on disk so it can be continued (or retried) even after
/// the app restarts. The partial work itself is already in the session history.
#[derive(serde::Serialize, serde::Deserialize, Default)]
struct Resume {
    /// History length before the stopped turn; a retry cuts the history back to it.
    base_len: usize,
    mode: String,
    /// The Swarm goal as the agents saw it (with attachments and knowledge passages).
    goal: String,
    claude_plan: bool,
    swarm: Option<(orchestrator::Plan, HashMap<String, String>)>,
}

fn resume_path(session_id: &str) -> PathBuf {
    let d = home().join("resume");
    let _ = std::fs::create_dir_all(&d);
    d.join(format!("{session_id}.json"))
}

fn load_resume(session_id: &str) -> Option<Resume> {
    serde_json::from_str(&std::fs::read_to_string(resume_path(session_id)).ok()?).ok()
}

fn clear_resume(session_id: &str) {
    let _ = std::fs::remove_file(resume_path(session_id));
}

fn tidy(msgs: &mut [Message]) {
    for m in msgs.iter_mut() {
        m.images.clear();
        if m.role == "tool" && m.content.len() > 4000 {
            m.content = agent::clip(&m.content, 4000);
        }
    }
}

/// The root agent of an Agent-mode turn. Shared with warm_up so both send the same prompt prefix.
fn main_spec(id: &str, model: String, task: String) -> AgentSpec {
    AgentSpec {
        id: id.into(),
        name: "Cognix".into(),
        role: "an expert software engineer and autonomous agent".into(),
        model,
        system_extra: String::new(),
        task,
        tools: None,
        depth: 0,
        parent: None,
        primary: true,
    }
}

/// `kind`: "new", "continue" (pick up a stopped turn where it left off) or "retry" (discard the
/// stopped turn's partial work and run it again).
async fn run_turn(st: Arc<AppState>, session_id: String, text: String, mode: String, images: Vec<String>, attachments: Vec<String>, kind: String) {
    let cfg = st.cfg();
    let emit = st.emitter();
    let cancel = Arc::new(AtomicBool::new(false));
    *st.cancel.lock().unwrap() = cancel.clone();
    let turn_id = format!("t{}", &uuid::Uuid::new_v4().simple().to_string()[..10]);
    st.turn_running.store(true, Ordering::SeqCst);
    emit(Event::TurnStart { session_id: session_id.clone(), turn_id: turn_id.clone(), mode: mode.clone() });

    let ctx = make_ctx(&st, &turn_id, emit.clone(), cancel);
    let ollama = ctx.ollama.clone();

    // Auto-RAG: ground the turn in the attached knowledge collections.
    let mut content = text.clone();
    if !cfg.rag_auto.is_empty() {
        if let Ok(hits) = st.rag.search_many(&ollama, &cfg.rag_auto, &text, 5).await {
            if !hits.is_empty() {
                content = format!(
                    "{text}\n\n<knowledge>\nPassages retrieved from the user's knowledge base (cite sources when you use them):\n\n{}\n</knowledge>",
                    rag::format_hits(&hits)
                );
            }
        }
    }

    let resume = load_resume(&session_id);
    clear_resume(&session_id);
    if kind == "retry" {
        if let Some(r) = &resume {
            if let Some(h) = st.histories.lock().unwrap().get_mut(&session_id) {
                h.truncate(r.base_len);
            }
        }
    }
    // A continued Swarm runs the steps that had not finished, toward its original goal.
    let swarm_resume = resume.filter(|r| kind == "continue" && r.mode == mode && r.swarm.is_some());
    let history = st.histories.lock().unwrap().get(&session_id).cloned().unwrap_or_default();
    let base_len = history.len();
    let claude_plan = swarm_resume.as_ref().map_or_else(|| cfg.routes_to_claude(&mode, &text, !images.is_empty()), |r| r.claude_plan);
    // The goal as the agents saw it (filled in below, once attachments are read), for a later resume.
    let seen_goal = Mutex::new(swarm_resume.as_ref().map(|r| r.goal.clone()).unwrap_or_default());
    let work = async {
        // Attachments: small ones go in as-is; large ones are read completely, chunk by chunk.
        if !attachments.is_empty() {
            content.push_str(&digest::attachments(&ctx, &attachments, &text, &turn_id).await?);
        }
        // Heavy turns: Claude Code plans, the local agents build (see `Config::routes_to_claude`).
        let resumed = swarm_resume.and_then(|r| r.swarm);
        let goal = if resumed.is_some() { seen_goal.lock().unwrap().clone() } else { content.clone() };
        *seen_goal.lock().unwrap() = goal.clone();
        match mode.as_str() {
            "swarm" | "agent" if claude_plan || resumed.is_some() => orchestrator::swarm(ctx.clone(), goal, history.clone(), claude_plan, resumed)
                .await
                .map(|t| [history.clone(), vec![Message::user(text.clone()), Message::assistant(t)]].concat()),
            "swarm" => orchestrator::swarm(ctx.clone(), goal, history.clone(), false, None)
                .await
                .map(|t| [history.clone(), vec![Message::user(text.clone()), Message::assistant(t)]].concat()),
            "council" => orchestrator::council(ctx.clone(), content.clone(), history.clone())
                .await
                .map(|t| [history.clone(), vec![Message::user(text.clone()), Message::assistant(t)]].concat()),
            _ => {
                let mut user = Message::user(content);
                user.images = images.clone();
                let mut h = history.clone();
                h.push(user);
                // Route to the vision model when the user attaches images.
                let vision = cfg.model_for("vision");
                let model = if !images.is_empty() && !cfg.roles.vision.is_empty() { vision } else { cfg.model_for("main") };
                let spec = main_spec(&turn_id, model, text.clone());
                agent::run_agent(ctx.clone(), spec, h).await.map(|o| o.messages)
            }
        }
    };
    // Race the turn against the stop flag. Dropping `work` aborts in-flight Ollama requests
    // (so the server stops generating) and kills running shell commands (kill_on_drop).
    let stop = ctx.cancel.clone();
    let result: anyhow::Result<Vec<Message>> = tokio::select! {
        r = work => r,
        _ = async {
            while !stop.load(Ordering::Relaxed) {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        } => Err(anyhow::anyhow!("cancelled")),
    };

    let files: Files = std::mem::take(&mut *ctx.turn_files.lock().unwrap());
    if !files.is_empty() {
        st.undo.lock().unwrap().entry(session_id.clone()).or_default().push(files);
    }
    let (ok, error) = match result {
        Ok(mut msgs) => {
            tidy(&mut msgs);
            st.histories.lock().unwrap().insert(session_id.clone(), msgs);
            (true, None)
        }
        Err(e) => {
            // Keep the request and the work done so far, so the next message can continue it.
            let partial = std::mem::take(&mut *ctx.partial.lock().unwrap());
            let swarm = ctx.swarm.lock().unwrap().take();
            let mut msgs = if partial.len() > base_len { partial } else { [history.clone(), vec![Message::user(text.clone())]].concat() };
            tidy(&mut msgs);
            let why = if e.to_string() == "cancelled" { "stopped by the user".to_string() } else { format!("failed: {}", agent::clip(&e.to_string(), 300)) };
            let note = swarm.as_ref().map(|(p, r)| orchestrator::progress_note(p, r)).unwrap_or_default();
            msgs.push(Message::assistant(format!(
                "[This turn was {why} before it finished. {note}If the user asks to continue, resume from here without redoing finished work.]"
            )));
            st.histories.lock().unwrap().insert(session_id.clone(), msgs);
            let r = Resume { base_len, mode: mode.clone(), goal: seen_goal.lock().unwrap().clone(), claude_plan, swarm };
            let _ = std::fs::write(resume_path(&session_id), serde_json::to_string(&r).unwrap_or_default());
            (false, Some(e.to_string()))
        }
    };
    emit(Event::TurnEnd { session_id, turn_id, ok, error });
    st.turn_running.store(false, Ordering::SeqCst);
    if ok && cfg.git_autopilot {
        let flows: Vec<_> = gitflow::load().into_iter().filter(|f| f.enabled && f.trigger.kind == "after_turn").collect();
        if !flows.is_empty() {
            tauri::async_runtime::spawn(run_flows(st.clone(), flows, "After an agent turn"));
        }
    }
}

// ───────────────────────────── git ─────────────────────────────

async fn run_flows(st: Arc<AppState>, flows: Vec<gitflow::Flow>, reason: &'static str) {
    let _guard = st.git_lock.lock().await;
    let (cfg, ws, emit) = (st.cfg(), st.workspace(), st.emitter());
    let ollama = Ollama::for_config(&cfg);
    for flow in &flows {
        let runner = gitflow::Runner {
            ws: &ws,
            ai: gitflow::GitAi { ollama: &ollama, config: &cfg },
            emit: &emit,
            run_id: format!("r{}", &uuid::Uuid::new_v4().simple().to_string()[..8]),
            flow,
            reason,
        };
        runner.run().await;
    }
}

/// Background loop for interval / on_change flows. Cheap when the autopilot is off.
async fn autopilot_loop(st: Arc<AppState>) {
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(15)).await;
        let cfg = st.cfg();
        if !cfg.git_autopilot || st.turn_running.load(Ordering::SeqCst) || st.git_lock.try_lock().is_err() {
            continue;
        }
        let flows: Vec<_> = gitflow::load().into_iter().filter(|f| f.enabled && matches!(f.trigger.kind.as_str(), "interval" | "on_change")).collect();
        if flows.is_empty() {
            continue;
        }
        let Ok(status) = git::status(&st.workspace()).await else { continue };
        if !status.repo || status.busy.is_some() {
            continue;
        }
        let due = st.autopilot.lock().await.due(&flows, &status);
        if !due.is_empty() {
            run_flows(st.clone(), due, "Autopilot").await;
        }
    }
}

/// Fetch / document / pull one watched project and record the outcome.
async fn watch_check(st: &Arc<AppState>, root: &str, cfg: &watch::WatchCfg, force_pull: bool) -> anyhow::Result<Option<watch::Update>> {
    let _guard = st.git_lock.lock().await;
    let current = git::status(&st.workspace()).await.map(|s| s.root).unwrap_or_default();
    let config = st.cfg();
    let emit = st.emitter();
    let r = watch::Check {
        root: std::path::Path::new(root),
        cfg,
        config: &config,
        emit: &emit,
        agent_busy: current == root && st.turn_running.load(Ordering::SeqCst),
        force_pull,
    }
    .run()
    .await;
    let mut w = st.watched.lock().unwrap();
    let e = w.entry(root.to_string()).or_default();
    e.last = Some(std::time::Instant::now());
    e.last_check = Some(chrono::Local::now().to_rfc3339());
    match &r {
        Ok(u) => {
            e.last_error = None;
            e.incoming = u.as_ref().filter(|u| !u.pulled).map(|u| u.commits.len() as u32).unwrap_or(0);
        }
        Err(err) => {
            e.last_error = Some(err.to_string());
            let p = std::path::Path::new(root);
            emit(Event::GitWatch {
                root: root.into(),
                project: p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
                kind: "error".into(),
                count: 0,
                detail: err.to_string(),
            });
        }
    }
    r
}

/// Background loop over every watched project, open or not.
async fn watch_loop(st: Arc<AppState>) {
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        for (root, cfg) in watch::load_all().into_iter().filter(|(_, c)| c.enabled) {
            let due = st.watched.lock().unwrap().get(&root).and_then(|w| w.last).map(|t| t.elapsed().as_secs() >= cfg.interval_min.max(1) * 60).unwrap_or(true);
            if due && std::path::Path::new(&root).is_dir() {
                let _ = watch_check(&st, &root, &cfg, false).await;
            }
        }
    }
}

async fn current_root(st: &AppState) -> R<String> {
    let s = err(git::status(&st.workspace()).await)?;
    if !s.repo {
        return Err("The working folder is not a git repository".into());
    }
    Ok(s.root)
}

fn project(st: &AppState, root: &str, cfg: watch::WatchCfg) -> watch::Project {
    let w = st.watched.lock().unwrap().get(root).cloned().unwrap_or_default();
    watch::Project {
        root: root.into(),
        name: std::path::Path::new(root).file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
        cfg,
        last_check: w.last_check,
        last_error: w.last_error,
        incoming: w.incoming,
        updates: watch::load_updates(root).len(),
    }
}

#[tauri::command]
async fn watch_get(state: S<'_>) -> R<(watch::Project, Vec<watch::Update>)> {
    let root = current_root(&state).await?;
    let cfg = watch::load_all().remove(&root).unwrap_or_default();
    let mut updates = watch::load_updates(&root);
    updates.reverse();
    Ok((project(&state, &root, cfg), updates))
}

#[tauri::command]
async fn watch_set(state: S<'_>, cfg: watch::WatchCfg) -> R<watch::Project> {
    let root = current_root(&state).await?;
    err(watch::save_cfg(&root, &cfg))?;
    // Check right away when it gets switched on.
    if cfg.enabled && state.watched.lock().unwrap().get(&root).and_then(|w| w.last).is_none() {
        let st = state.inner().clone();
        let (r2, c2) = (root.clone(), cfg.clone());
        tauri::async_runtime::spawn(async move {
            let _ = watch_check(&st, &r2, &c2, false).await;
        });
    }
    Ok(project(&state, &root, cfg))
}

#[tauri::command(async)]
fn watch_projects(state: S<'_>) -> Vec<watch::Project> {
    watch::load_all().into_iter().filter(|(_, c)| c.enabled).map(|(root, cfg)| project(&state, &root, cfg)).collect()
}

#[tauri::command(async)]
fn watch_disable(root: String) -> R<()> {
    let mut cfg = watch::load_all().remove(&root).unwrap_or_default();
    cfg.enabled = false;
    err(watch::save_cfg(&root, &cfg))
}

#[tauri::command]
async fn watch_clear(state: S<'_>) -> R<()> {
    watch::clear_updates(&current_root(&state).await?);
    Ok(())
}

#[tauri::command]
async fn watch_now(state: S<'_>, pull: bool) -> R<Option<watch::Update>> {
    let root = current_root(&state).await?;
    let cfg = watch::load_all().remove(&root).unwrap_or_default();
    err(watch_check(state.inner(), &root, &cfg, pull).await)
}

#[tauri::command]
async fn git_status(state: S<'_>) -> R<git::Status> {
    err(git::status(&state.workspace()).await)
}

#[tauri::command]
async fn git_diff(state: S<'_>, path: String, staged: bool, untracked: bool) -> R<String> {
    err(git::diff(&state.workspace(), &path, staged, untracked).await)
}

#[tauri::command]
async fn git_log(state: S<'_>, limit: Option<usize>) -> R<Vec<git::Commit>> {
    err(git::log(&state.workspace(), limit.unwrap_or(150)).await)
}

#[tauri::command]
async fn git_show(state: S<'_>, hash: String) -> R<String> {
    err(git::show(&state.workspace(), &hash).await)
}

#[tauri::command]
async fn git_branches(state: S<'_>) -> R<Vec<git::Branch>> {
    err(git::branches(&state.workspace()).await)
}

#[tauri::command]
async fn git_stage(state: S<'_>, paths: Vec<String>) -> R<()> {
    err(git::stage(&state.workspace(), &paths).await)
}

#[tauri::command]
async fn git_unstage(state: S<'_>, paths: Vec<String>) -> R<()> {
    err(git::unstage(&state.workspace(), &paths).await)
}

#[tauri::command]
async fn git_commit(state: S<'_>, subject: String, body: String) -> R<String> {
    err(git::commit(&state.workspace(), &subject, &body).await)
}

#[tauri::command]
async fn git_push(state: S<'_>) -> R<String> {
    err(git::push(&state.workspace()).await)
}

#[tauri::command]
async fn git_pull(state: S<'_>, rebase: bool) -> R<String> {
    err(git::pull(&state.workspace(), rebase).await)
}

#[tauri::command]
async fn git_checkout(state: S<'_>, branch: String, create: bool) -> R<()> {
    err(git::checkout(&state.workspace(), &branch, create).await)
}

#[tauri::command]
async fn git_init(state: S<'_>) -> R<()> {
    err(git::init(&state.workspace()).await)
}

#[tauri::command]
async fn git_commit_message(state: S<'_>) -> R<(String, String)> {
    let cfg = state.cfg();
    let ollama = Ollama::for_config(&cfg);
    err(gitflow::GitAi { ollama: &ollama, config: &cfg }.commit_message(&state.workspace()).await)
}

#[tauri::command]
async fn git_repo_info(state: S<'_>) -> R<git::RepoInfo> {
    err(git::repo_info(&state.workspace()).await)
}

#[tauri::command(async)]
fn git_gitignore_preview(stacks: Vec<String>) -> String {
    git::gitignore(&stacks)
}

/// Guided init / connect. Progress is reported as GitLog events of a "Repository setup" run.
#[tauri::command]
async fn git_setup(state: S<'_>, req: git::SetupReq) -> R<()> {
    let st = state.inner().clone();
    let _guard = st.git_lock.lock().await;
    let emit = st.emitter();
    let run_id = format!("r{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let log = |step: &str, status: &str, detail: String| {
        emit(Event::GitLog {
            run_id: run_id.clone(),
            flow: "Repository setup".into(),
            step: step.into(),
            status: status.into(),
            detail,
            at: chrono::Local::now().to_rfc3339(),
        })
    };
    log("flow", "start", String::new());
    let r = git::setup(&st.workspace(), &req, &log).await;
    log("flow", if r.is_ok() { "done" } else { "err" }, r.as_ref().err().map(|e| e.to_string()).unwrap_or_default());
    err(r)
}

#[tauri::command(async)]
fn git_flows() -> Vec<gitflow::Flow> {
    gitflow::load()
}

#[tauri::command(async)]
fn git_save_flows(flows: Vec<gitflow::Flow>) -> R<()> {
    err(gitflow::save(&flows))
}

#[tauri::command(async)]
fn git_flow_presets() -> Vec<gitflow::Flow> {
    gitflow::presets()
}

#[tauri::command]
async fn git_draft_flow(state: S<'_>, description: String) -> R<gitflow::Flow> {
    let cfg = state.cfg();
    let ollama = Ollama::for_config(&cfg);
    err(gitflow::GitAi { ollama: &ollama, config: &cfg }.draft_flow(&description).await)
}

#[tauri::command]
async fn git_run_flow(state: S<'_>, id: String) -> R<()> {
    let flow = gitflow::load().into_iter().find(|f| f.id == id).ok_or("Flow not found")?;
    if state.git_lock.try_lock().is_err() {
        return Err("Another git flow is running".into());
    }
    tauri::async_runtime::spawn(run_flows(state.inner().clone(), vec![flow], "Run manually"));
    Ok(())
}

#[tauri::command]
async fn send_message(state: S<'_>, session_id: String, text: String, mode: String, images: Option<Vec<String>>, attachments: Option<Vec<String>>, kind: Option<String>) -> R<()> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn(run_turn(st, session_id, text, mode, images.unwrap_or_default(), attachments.unwrap_or_default(), kind.unwrap_or_else(|| "new".into())));
    Ok(())
}

/// Identify files and extract a preview of their text (for the attachment chips).
#[tauri::command]
async fn inspect_files(paths: Vec<String>) -> Vec<docs::DocInfo> {
    tokio::task::spawn_blocking(move || paths.iter().map(|p| docs::inspect(std::path::Path::new(p))).collect()).await.unwrap_or_default()
}

/// Pasted files have no path: store them, then inspect like any other file.
#[tauri::command]
async fn upload_file(name: String, data: String) -> R<docs::DocInfo> {
    let p = err(docs::save_upload(&name, &data))?;
    Ok(tokio::task::spawn_blocking(move || docs::inspect(&p)).await.map_err(|e| e.to_string())?)
}

/// Called while the user types: preload the main model and its prompt prefix (Agent mode only).
#[tauri::command]
async fn warm_up(state: S<'_>, session_id: String) -> R<()> {
    let st = state.inner().clone();
    if st.warming.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    let ctx = make_ctx(&st, "warmup", Arc::new(|_| {}), Arc::new(AtomicBool::new(false)));
    let history = st.histories.lock().unwrap().get(&session_id).cloned().unwrap_or_default();
    let spec = main_spec("warmup", ctx.config.model_for("main"), String::new());
    let r = agent::warm(&ctx, &spec, history).await;
    st.warming.store(false, Ordering::SeqCst);
    err(r)
}

#[tauri::command(async)]
fn cancel_turn(state: S<'_>) {
    state.cancel.lock().unwrap().store(true, Ordering::Relaxed);
    state.approvals.deny_all();
}

#[tauri::command(async)]
fn respond_approval(state: S<'_>, id: String, decision: String, tool: Option<String>) {
    state.approvals.respond(&id, &decision, tool.as_deref());
}

#[tauri::command(async)]
fn undo_last_turn(state: S<'_>, session_id: String) -> R<Vec<String>> {
    let files = state.undo.lock().unwrap().get_mut(&session_id).and_then(|v| v.pop()).ok_or("Nothing to undo")?;
    let mut restored = vec![];
    for (p, before) in files.into_iter().rev() {
        let r = match before {
            Some(c) => std::fs::write(&p, c),
            None => std::fs::remove_file(&p),
        };
        if r.is_ok() {
            restored.push(p.to_string_lossy().to_string());
        }
    }
    Ok(restored)
}

#[tauri::command(async)]
fn undo_depth(state: S<'_>, session_id: String) -> usize {
    state.undo.lock().unwrap().get(&session_id).map_or(0, |v| v.len())
}

// ───────────────────────────── sessions ─────────────────────────────

fn sessions_dir() -> PathBuf {
    let d = home().join("sessions");
    let _ = std::fs::create_dir_all(&d);
    d
}

#[tauri::command(async)]
fn list_sessions() -> Vec<Value> {
    let mut out: Vec<Value> = std::fs::read_dir(sessions_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|t| serde_json::from_str::<Value>(&t).ok())
        .map(|v| json!({ "id": v["id"], "title": v["title"], "updated": v["updated"], "workspace": v["workspace"] }))
        .collect();
    out.sort_by(|a, b| b["updated"].as_str().cmp(&a["updated"].as_str()));
    out
}

#[tauri::command(async)]
fn save_session(state: S<'_>, id: String, title: String, ui: Value) -> R<()> {
    let history = state.histories.lock().unwrap().get(&id).cloned().unwrap_or_default();
    let v = json!({
        "id": id, "title": title, "updated": chrono::Local::now().to_rfc3339(),
        "workspace": state.workspace(), "history": history, "ui": ui,
    });
    err(std::fs::write(sessions_dir().join(format!("{id}.json")), v.to_string()).map_err(Into::into))
}

#[tauri::command(async)]
fn load_session(state: S<'_>, id: String) -> R<Value> {
    let t = std::fs::read_to_string(sessions_dir().join(format!("{id}.json"))).map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&t).map_err(|e| e.to_string())?;
    let history: Vec<Message> = serde_json::from_value(v["history"].clone()).unwrap_or_default();
    state.histories.lock().unwrap().insert(id, history);
    Ok(v["ui"].clone())
}

#[tauri::command(async)]
fn delete_session(state: S<'_>, id: String) {
    state.histories.lock().unwrap().remove(&id);
    clear_resume(&id);
    let _ = std::fs::remove_file(sessions_dir().join(format!("{id}.json")));
}

#[tauri::command(async)]
fn clear_session(state: S<'_>, id: String) {
    state.histories.lock().unwrap().remove(&id);
    clear_resume(&id);
}

// ───────────────────────────── config & models ─────────────────────────────

#[tauri::command(async)]
fn get_config(state: S<'_>) -> Config {
    state.cfg()
}

#[tauri::command(async)]
fn save_config(app: tauri::AppHandle, state: S<'_>, config: Config) -> R<Config> {
    let c = store_config(state, config)?;
    tray::sync_items(&app, &c);
    Ok(c)
}

fn store_config(state: S<'_>, config: Config) -> R<Config> {
    err(config.save())?;
    let old = state.cfg();
    if old.engine != config.engine || old.llamacpp_path != config.llamacpp_path || old.llamacpp_port != config.llamacpp_port {
        llamacpp::shutdown();
    }
    *state.config.write().unwrap() = config.clone();
    Ok(config)
}

#[tauri::command(async)]
fn autostart_get(app: tauri::AppHandle) -> bool {
    use tauri_plugin_autostart::ManagerExt;
    app.autolaunch().is_enabled().unwrap_or(false)
}

#[tauri::command(async)]
fn autostart_set(app: tauri::AppHandle, enabled: bool) -> R<bool> {
    use tauri_plugin_autostart::ManagerExt;
    let l = app.autolaunch();
    let r = if enabled { l.enable() } else { l.disable() };
    r.map_err(|e| e.to_string())?;
    Ok(l.is_enabled().unwrap_or(enabled))
}

#[tauri::command(async)]
fn set_workspace(state: S<'_>, path: String) -> R<Config> {
    let mut c = state.cfg();
    c.workspace = Some(path);
    store_config(state, c)
}

/// New project: create `parent/name` (empty, or reuse an existing empty folder), optionally start a
/// git repository in it, and make it the working folder.
#[tauri::command]
async fn create_project(state: S<'_>, parent: String, name: String, git_init: bool) -> R<Config> {
    let name = name.trim();
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\']) {
        return Err("Use a folder name without slashes.".into());
    }
    let dir = PathBuf::from(parent.trim()).join(name);
    if dir.exists() && std::fs::read_dir(&dir).map_or(true, |mut d| d.next().is_some()) {
        return Err(format!("{} already exists and is not empty.", dir.display()));
    }
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    if git_init {
        err(git::init(&dir).await)?;
    }
    set_workspace(state, dir.to_string_lossy().to_string())
}

#[tauri::command]
async fn claude_usage(state: S<'_>) -> R<claude::Usage> {
    Ok(claude::usage(&state.cfg()).await)
}

/// The llama.cpp binary and the GPU it would use, for Settings.
#[tauri::command]
async fn gpu_engine_status(path: String) -> R<Value> {
    Ok(llamacpp::status(&path).await)
}

#[tauri::command]
async fn claude_status(state: S<'_>) -> R<Option<String>> {
    Ok(claude::version(&state.cfg()).await)
}

#[tauri::command]
async fn ollama_status(state: S<'_>) -> R<Value> {
    let o = state.ollama();
    match o.version().await {
        Ok(v) => Ok(json!({
            "online": true, "version": v, "url": o.base,
            "models": o.tags().await.unwrap_or(json!([])),
            "running": o.ps().await.unwrap_or(json!([])),
        })),
        Err(e) => Ok(json!({ "online": false, "error": e.to_string(), "url": o.base, "models": [], "running": [] })),
    }
}

#[tauri::command]
async fn model_capabilities(state: S<'_>, model: String) -> R<Vec<String>> {
    Ok(state.ollama().capabilities(&model).await)
}

#[tauri::command]
async fn auto_assign_roles(state: S<'_>) -> R<Config> {
    let models = err(state.ollama().tags().await)?;
    let list: Vec<(String, u64)> = models
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| (m["name"].as_str().unwrap_or("").to_string(), m["size"].as_u64().unwrap_or(0)))
        .collect();
    let mut c = state.cfg();
    c.roles = config::auto_assign(&list);
    store_config(state, c)
}

#[tauri::command(async)]
fn model_catalog() -> Value {
    let hw = catalog::hardware();
    let ram = hw["ram_gb"].as_f64().unwrap_or(8.0);
    json!({ "hardware": hw, "entries": catalog::CATALOG, "combos": catalog::combos(ram) })
}

#[tauri::command]
async fn pull_model(state: S<'_>, model: String) -> R<()> {
    let o = state.ollama();
    let emit = state.emitter();
    let m = model.clone();
    let res = o
        .pull(&model, |status, completed, total| {
            emit(Event::PullProgress { model: m.clone(), status: status.into(), completed, total })
        })
        .await;
    let status = match &res {
        Ok(_) => "success".to_string(),
        Err(e) => format!("error: {e}"),
    };
    emit(Event::PullProgress { model, status, completed: 0, total: 0 });
    err(res)
}

#[tauri::command]
async fn delete_model(state: S<'_>, model: String) -> R<()> {
    err(state.ollama().delete(&model).await)
}

// ───────────────────────────── skills ─────────────────────────────

#[tauri::command(async)]
fn list_skills(state: S<'_>) -> Vec<skills::Skill> {
    skills::cached(Some(&state.workspace())).0.as_ref().clone()
}

#[tauri::command(async)]
fn list_agent_templates(state: S<'_>) -> Vec<skills::AgentTemplate> {
    skills::cached(Some(&state.workspace())).1.as_ref().clone()
}

#[tauri::command(async)]
fn read_text(path: String) -> R<String> {
    std::fs::read_to_string(path).map_err(|e| e.to_string())
}

#[tauri::command(async)]
fn create_skill(state: S<'_>, name: String, description: String, instructions: String, scope: String) -> R<String> {
    let dir = if scope == "project" { state.workspace().join(".cognix/skills") } else { skills::cognix_skills_dir() };
    let r = err(skills::create_skill(&dir, &name, &description, &instructions)).map(|p| p.to_string_lossy().into());
    skills::invalidate();
    r
}

#[tauri::command(async)]
fn delete_skill(path: String) -> R<()> {
    let p = PathBuf::from(&path);
    let allowed = p.starts_with(skills::cognix_skills_dir()) || path.contains("/.cognix/skills/");
    if !allowed {
        return Err("Only Cognix skills can be deleted here; Claude Code skills are left untouched.".into());
    }
    let r = std::fs::remove_dir_all(p.parent().unwrap()).map_err(|e| e.to_string());
    skills::invalidate();
    r
}

/// Ask a local model to draft a SKILL.md from a plain-language idea.
#[tauri::command]
async fn draft_skill(state: S<'_>, idea: String) -> R<Value> {
    let c = state.cfg();
    let schema = json!({ "type": "object", "properties": {
        "name": { "type": "string" }, "description": { "type": "string" }, "instructions": { "type": "string" } },
        "required": ["name", "description", "instructions"] });
    err(state
        .ollama()
        .chat_json(
            &c.model_for("main"),
            &[
                Message::system("You write agent skills (SKILL.md). name: kebab-case. description: one sentence saying WHEN to use it, starting with 'Use when'. instructions: clear Markdown with numbered steps, checklists, commands, and pitfalls. Write in the user's language."),
                Message::user(idea),
            ],
            schema,
            // Same num_ctx as chat: a different value makes Ollama reload the model.
            json!({ "temperature": 0.4, "num_ctx": c.num_ctx }),
        )
        .await)
}

// ───────────────────────────── knowledge (RAG) ─────────────────────────────

#[tauri::command(async)]
fn rag_list(state: S<'_>) -> Vec<rag::CollectionInfo> {
    state.rag.list()
}

#[tauri::command]
async fn rag_index(state: S<'_>, name: String, paths: Vec<String>, embed_model: Option<String>) -> R<rag::CollectionInfo> {
    let model = embed_model.filter(|m| !m.is_empty()).unwrap_or_else(|| state.cfg().model_for("embed"));
    let model = if model == state.cfg().roles.main && state.cfg().roles.embed.is_empty() { String::new() } else { model };
    err(state.rag.index(&state.ollama(), &state.emitter(), &name, &paths, &model).await)
}

#[tauri::command]
async fn rag_search(state: S<'_>, name: String, query: String, k: Option<usize>) -> R<Vec<rag::Hit>> {
    err(state.rag.search(&state.ollama(), &name, &query, k.unwrap_or(6)).await)
}

#[tauri::command(async)]
fn rag_delete(state: S<'_>, name: String) -> R<()> {
    err(state.rag.delete(&name))
}

// ───────────────────────────── forge ─────────────────────────────

#[tauri::command]
async fn forge_detect() -> forge::Backends {
    forge::detect().await
}

#[tauri::command(async)]
fn forge_datasets() -> Vec<forge::DatasetInfo> {
    forge::list_datasets()
}

#[tauri::command(async)]
fn forge_examples(name: String) -> Vec<Value> {
    forge::read_examples(&name).into_iter().take(50).collect()
}

#[tauri::command]
async fn forge_synthesize(state: S<'_>, name: String, collection: String, model: Option<String>, system: String, max_chunks: usize, pairs: usize) -> R<forge::DatasetInfo> {
    let m = model.filter(|m| !m.is_empty()).unwrap_or_else(|| state.cfg().model_for("main"));
    err(forge::synthesize(&state.ollama(), &state.rag, &state.emitter(), &name, &collection, &m, &system, max_chunks, pairs, state.cfg().num_ctx).await)
}

#[tauri::command(async)]
fn forge_import_jsonl(name: String, path: String) -> R<forge::DatasetInfo> {
    err(forge::import_jsonl(&name, &path))
}

#[tauri::command(async)]
fn forge_add_example(name: String, system: String, prompt: String, response: String) -> R<forge::DatasetInfo> {
    err(forge::add_example(&name, &system, &prompt, &response))
}

#[tauri::command]
async fn forge_bake(state: S<'_>, req: Value) -> R<String> {
    let r: forge::BakeReq = serde_json::from_value(req).map_err(|e| e.to_string())?;
    err(forge::bake(&state.emitter(), r).await)
}

#[tauri::command]
async fn forge_train(state: S<'_>, req: Value) -> R<String> {
    let r: forge::TrainReq = serde_json::from_value(req).map_err(|e| e.to_string())?;
    let emit = state.emitter();
    let job = format!("train:{}", r.name);
    let res = forge::train(&state.ollama(), &emit, r).await;
    if let Err(e) = &res {
        emit(Event::ForgeLog { job, line: format!("✗ {e}"), finished: true, ok: false });
    }
    err(res)
}

#[tauri::command(async)]
fn forge_export(req: Value) -> R<String> {
    let r: forge::TrainReq = serde_json::from_value(req).map_err(|e| e.to_string())?;
    err(forge::export_bundle(&r))
}

#[tauri::command]
async fn forge_import_model(state: S<'_>, name: String, path: String, base: String, system: String) -> R<String> {
    let job = format!("import:{name}");
    err(forge::import_model(&state.ollama(), &state.emitter(), &name, &path, &base, &system, &job).await)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let state = Arc::new(AppState { config: RwLock::new(Config::load()), ..Default::default() });
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        // Launched at login with --background: start in the menu bar without opening the window.
        .plugin(tauri_plugin_autostart::init(tauri_plugin_autostart::MacosLauncher::LaunchAgent, Some(vec!["--background"])))
        .manage(state)
        .setup(|app| {
            let handle = app.handle().clone();
            let st = app.state::<Arc<AppState>>().inner().clone();
            let h2 = handle.clone();
            let _ = st.emit.set(Arc::new(move |e: Event| {
                tray::notify(&h2, &e);
                let _ = h2.emit("cognix", &e);
            }));
            let items = tray::build(&handle, &st)?;
            app.manage(items);
            if std::env::args().any(|a| a == "--background") {
                tray::hide_window(&handle);
            }
            let ws = st.workspace();
            std::thread::spawn(move || {
                skills::cached(Some(&ws));
            });
            tauri::async_runtime::spawn(autopilot_loop(st.clone()));
            tauri::async_runtime::spawn(watch_loop(st));
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let st = window.state::<Arc<AppState>>();
                if st.cfg().background {
                    api.prevent_close();
                    tray::hide_window(window.app_handle());
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            send_message, inspect_files, upload_file, warm_up, cancel_turn, respond_approval, undo_last_turn, undo_depth,
            list_sessions, save_session, load_session, delete_session, clear_session,
            get_config, save_config, set_workspace, create_project, ollama_status, gpu_engine_status, claude_status, claude_usage, model_capabilities, auto_assign_roles,
            model_catalog, pull_model, delete_model,
            list_skills, list_agent_templates, read_text, create_skill, delete_skill, draft_skill,
            rag_list, rag_index, rag_search, rag_delete,
            forge_detect, forge_datasets, forge_examples, forge_synthesize, forge_import_jsonl, forge_add_example,
            forge_bake, forge_train, forge_export, forge_import_model,
            git_status, git_diff, git_log, git_show, git_branches, git_stage, git_unstage, git_commit, git_push, git_pull,
            git_checkout, git_init, git_repo_info, git_gitignore_preview, git_setup, git_commit_message, git_flows, git_save_flows, watch_get, watch_set, watch_projects, watch_disable, watch_clear, watch_now, autostart_get, autostart_set, git_flow_presets, git_draft_flow, git_run_flow,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Cognix")
        .run(|app, event| {
            // macOS: clicking the Dock icon while the window is hidden brings it back.
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = event {
                tray::show_window(app);
            }
            if let tauri::RunEvent::Exit = event {
                llamacpp::shutdown();
            }
            let _ = (app, event);
        });
}

// ───────────────────────────── headless CLI ─────────────────────────────

fn cli_print(approvals: &Arc<Approvals>, last: &Mutex<String>, e: Event) {
    use std::io::Write;
    const DIM: &str = "\x1b[2m";
    const CYAN: &str = "\x1b[36m";
    const VIOLET: &str = "\x1b[35m";
    const GREEN: &str = "\x1b[32m";
    const RED: &str = "\x1b[31m";
    const RST: &str = "\x1b[0m";
    let mut out = std::io::stdout();
    let switch_to = |id: &str| {
        let mut l = last.lock().unwrap();
        let changed = *l != id;
        *l = id.to_string();
        changed
    };
    match e {
        Event::AgentStart { agent_id, parent_id, name, role, model, .. } => {
            switch_to(&agent_id);
            let indent = if parent_id.is_some() { "  " } else { "" };
            println!("\n{indent}{VIOLET}◆ {name}{RST} {DIM}{model} · {role}{RST}");
        }
        Event::Token { agent_id, text } => {
            if switch_to(&agent_id) {
                println!("\n{DIM}[{agent_id}]{RST}");
            }
            print!("{text}");
        }
        Event::Thinking { agent_id, text } => {
            switch_to(&agent_id);
            print!("{DIM}{text}{RST}");
        }
        Event::ToolCall { name, args, .. } => {
            let a = agent::clip(&args.to_string(), 140);
            println!("\n{CYAN}  ⏺ {name}{RST} {DIM}{a}{RST}");
        }
        Event::ToolResult { ok, output, diff, .. } => {
            let color = if ok { GREEN } else { RED };
            let first = output.lines().next().unwrap_or("").to_string();
            println!("{color}  ⎿ {}{RST}", agent::clip(&first, 160));
            if let Some(d) = diff {
                for l in d.lines().take(40) {
                    let c = if l.starts_with('+') { GREEN } else if l.starts_with('-') { RED } else { DIM };
                    println!("    {c}{l}{RST}");
                }
            }
        }
        Event::Plan { plan, .. } => {
            println!("\n{VIOLET}Plan:{RST}");
            for s in plan["steps"].as_array().into_iter().flatten() {
                println!("  {} {} {DIM}({} · {}){RST}", s["id"].as_str().unwrap_or(""), s["title"].as_str().unwrap_or(""), s["agent_name"].as_str().unwrap_or(""), s["model_role"].as_str().unwrap_or(""));
            }
        }
        Event::Phase { detail, .. } => println!("\n{DIM}── {detail} ──{RST}"),
        Event::Todos { todos, .. } => {
            for t in todos.as_array().into_iter().flatten() {
                let mark = match t["status"].as_str() { Some("done") => "✓", Some("in_progress") => "▸", _ => "○" };
                println!("  {DIM}{mark} {}{RST}", t["content"].as_str().unwrap_or(""));
            }
        }
        Event::Request { model, loaded, prompt_tokens_est, .. } => {
            let load = if loaded { "" } else { "loading model · " };
            eprintln!("{DIM}  [{model} · {load}reading ~{prompt_tokens_est} prompt tokens…]{RST}");
        }
        Event::Stats { model, prompt_tokens, output_tokens, tokens_per_sec, prompt_secs, load_secs, .. } => {
            println!("\n{DIM}  [{model} · load {load_secs:.1}s · prompt {prompt_tokens} tok in {prompt_secs:.1}s · {output_tokens} tok · {tokens_per_sec:.1} t/s]{RST}");
        }
        Event::Approval { id, tool, args, reason, .. } => {
            let approvals = approvals.clone();
            std::thread::spawn(move || {
                println!("\n\x1b[33m⚠ {reason}\x1b[0m\n{}\nAllow {tool}? [y]es / [n]o / [a]lways: ", agent::clip(&args.to_string(), 600));
                let mut s = String::new();
                let _ = std::io::stdin().read_line(&mut s);
                let d = match s.trim() { "y" | "yes" | "s" | "si" => "allow", "a" | "always" => "always", _ => "deny" };
                approvals.respond(&id, d, Some(&tool));
            });
        }
        Event::TurnEnd { ok, error, .. } => {
            if !ok {
                println!("\n{RED}✗ {}{RST}", error.unwrap_or_default());
            }
            println!();
        }
        Event::RagProgress { done, total, .. } => print!("\r{DIM}indexing {done}/{total}{RST}"),
        Event::ForgeLog { line, .. } => println!("{line}"),
        _ => {}
    }
    let _ = out.flush();
}

/// Run one turn without the GUI. Used by `cognix-cli`.
pub async fn headless(prompt: String, mode: String, workspace: PathBuf, permission: Option<String>, model: Option<String>) -> i32 {
    let mut cfg = Config::load();
    if let Some(p) = permission {
        cfg.permission_mode = p;
    }
    cfg.workspace = Some(workspace.to_string_lossy().into());
    if cfg.roles.main.is_empty() {
        if let Ok(tags) = Ollama::for_config(&cfg).tags().await {
            let list: Vec<(String, u64)> = tags
                .as_array()
                .into_iter()
                .flatten()
                .map(|m| (m["name"].as_str().unwrap_or("").to_string(), m["size"].as_u64().unwrap_or(0)))
                .collect();
            cfg.roles = config::auto_assign(&list);
        }
    }
    if let Some(m) = model {
        cfg.roles.main = m;
    }
    let st = Arc::new(AppState { config: RwLock::new(cfg), ..Default::default() });
    let approvals = st.approvals.clone();
    let last = Arc::new(Mutex::new(String::new()));
    let ok = Arc::new(AtomicBool::new(true));
    let ok2 = ok.clone();
    let _ = st.emit.set(Arc::new(move |e: Event| {
        if let Event::TurnEnd { ok: false, .. } = &e {
            ok2.store(false, Ordering::Relaxed);
        }
        cli_print(&approvals, &last, e)
    }));
    run_turn(st, "cli".into(), prompt, mode, vec![], vec![], "new".into()).await;
    llamacpp::shutdown();
    if ok.load(Ordering::Relaxed) { 0 } else { 1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Real model, several minutes on CPU: COGNIX_TEST_MODEL=qwen3:4b cargo test digest_reads_every_part -- --ignored --nocapture
    #[tokio::test]
    #[ignore]
    async fn digest_reads_every_part() {
        let dir = std::env::temp_dir().join(format!("cognix-digest-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        // Varied, realistic-looking prose (identical repeated sentences make small models loop).
        let filler = |topic: &str| {
            let subjects = ["The facilities team", "Regional staff", "The audit group", "Procurement", "The help desk", "Field engineers"];
            let verbs = ["reviewed", "updated", "documented", "scheduled", "summarized", "discussed"];
            let objects = ["maintenance windows", "shift rotations", "supplier contracts", "training sessions", "ticket backlogs", "safety drills"];
            let mut t = format!("{topic} ");
            for i in 0..36 {
                t.push_str(&format!("{} {} the {} for week {}. ", subjects[i % 6], verbs[(i / 2) % 6], objects[(i * 5) % 6], i + 1));
            }
            t
        };
        let doc = format!(
            "# Annual operations report\n\n## Section 1\n{}\nThe internal codename of the new platform is ORION-7.\n{}\n\n## Section 2\n{}\nThe approved hardware budget is exactly $48,250.\n{}\n\n## Section 3\n{}\nThe production launch date is March 14, 2027.\n{}\n",
            filler("Intro."), filler("More."), filler("Finance."), filler("More."), filler("Timeline."), filler("End.")
        );
        let path = dir.join("report.md");
        std::fs::write(&path, &doc).unwrap();

        let mut cfg = Config::load();
        cfg.num_ctx = 3072;
        cfg.show_thinking = true;
        cfg.effort = "medium".into();
        if let Ok(m) = std::env::var("COGNIX_TEST_MODEL") {
            cfg.roles.fast = m;
        }
        let st = Arc::new(AppState { config: RwLock::new(cfg), ..Default::default() });
        let tokens = Arc::new(Mutex::new(String::new()));
        let t2 = tokens.clone();
        let ctx = make_ctx(&st, "t-digest", Arc::new(move |e: Event| if let Event::Token { text, .. } = e { t2.lock().unwrap().push_str(&text) }), Arc::new(AtomicBool::new(false)));
        let t = std::time::Instant::now();
        let block = digest::attachments(&ctx, &[path.to_string_lossy().into()], "List the codename, the budget and the launch date.", "t-digest").await.unwrap();
        println!("doc {} chars → {:.0}s\n{block}", doc.len(), t.elapsed().as_secs_f64());
        assert!(block.contains("parts=\""), "expected chunked reading");
        for fact in ["ORION-7", "48,250", "March 14"] {
            assert!(block.contains(fact), "missing {fact}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore]
    fn time_skill_loading() {
        for _ in 0..2 {
            let t = std::time::Instant::now();
            let s = skills::load_skills(None);
            let a = skills::load_agent_templates(None);
            println!("{} skills, {} templates in {:?}", s.len(), a.len(), t.elapsed());
        }
    }

    #[test]
    fn effort_controls_reasoning_and_steps() {
        let caps = vec!["completion".to_string(), "thinking".to_string()];
        let mut c = Config { effort: "low".into(), ..Default::default() };
        assert_eq!(c.think("qwen3:8b", &caps), Some(serde_json::json!(false)));
        assert_eq!(c.steps(), 20);
        assert_eq!(c.verify_rounds(), 0);
        c.effort = "medium".into();
        assert_eq!(c.think("qwen3:8b", &caps), Some(serde_json::json!(false)));
        assert_eq!(c.think("llama3.1:8b", &["completion".to_string()]), None);
        let forced = vec!["thinking".to_string(), "always_thinks".to_string()];
        assert_eq!(c.think("qwen3:4b", &forced), Some(serde_json::json!(true)));
        c.effort = "high".into();
        assert_eq!(c.think("qwen3:8b", &caps), Some(serde_json::json!(true)));
        assert_eq!(c.think("gpt-oss:20b", &caps), Some(serde_json::json!("medium")));
        c.effort = "max".into();
        assert_eq!(c.think("gpt-oss:20b", &caps), Some(serde_json::json!("high")));
        assert_eq!((c.steps(), c.verify_rounds()), (100, 3));
    }

    #[tokio::test]
    async fn watch_documents_and_pulls_remote_changes() {
        let base = std::env::temp_dir().join(format!("cognix-watch-{}", uuid::Uuid::new_v4().simple()));
        let (remote, a, b) = (base.join("remote.git"), base.join("a"), base.join("b"));
        std::fs::create_dir_all(&base).unwrap();
        let sh = |dir: &std::path::Path, args: &[&str]| {
            let o = std::process::Command::new("git").args(args).current_dir(dir).output().unwrap();
            assert!(o.status.success(), "git {:?}: {}", args, String::from_utf8_lossy(&o.stderr));
        };
        sh(&base, &["init", "--bare", "-b", "main", remote.to_str().unwrap()]);
        for d in [&a, &b] {
            sh(&base, &["clone", "-q", remote.to_str().unwrap(), d.to_str().unwrap()]);
            sh(d, &["config", "user.email", "t@example.com"]);
            sh(d, &["config", "user.name", "Test"]);
        }
        std::fs::write(a.join("readme.md"), "v1\n").unwrap();
        sh(&a, &["add", "-A"]);
        sh(&a, &["commit", "-qm", "init"]);
        sh(&a, &["push", "-q", "-u", "origin", "main"]);
        sh(&b, &["pull", "-q", "origin", "main"]);
        sh(&b, &["branch", "-q", "--set-upstream-to=origin/main", "main"]);
        // A teammate pushes two commits.
        std::fs::write(a.join("api.rs"), "pub fn f() {}\n").unwrap();
        sh(&a, &["add", "-A"]);
        sh(&a, &["commit", "-qm", "feat: add api"]);
        std::fs::write(a.join("readme.md"), "v2\n").unwrap();
        sh(&a, &["commit", "-qam", "docs: update readme"]);
        sh(&a, &["push", "-q"]);

        let config = Config::default();
        let emit: Emitter = Arc::new(|_| {});
        // AI summaries are off here: this test is about fetch/document/pull, not the model.
        let cfg = watch::WatchCfg { enabled: true, document: true, ..Default::default() };
        let config = Config { roles: config::Roles { fast: "none".into(), ..Default::default() }, ollama_url: "http://127.0.0.1:9".into(), ..config };
        let check = |force| watch::Check { root: &b, cfg: &cfg, config: &config, emit: &emit, agent_busy: false, force_pull: force };

        // Uncommitted work blocks a fast-forward pull, but the update is still documented.
        std::fs::write(b.join("wip.txt"), "draft\n").unwrap();
        let u = check(false).run().await.unwrap().expect("incoming update");
        assert_eq!(u.commits.len(), 2);
        assert!(!u.pulled && u.note.contains("uncommitted"), "note: {}", u.note);
        let doc = std::fs::read_to_string(b.join(".cognix/UPDATES.md")).unwrap();
        assert!(doc.contains("feat: add api") && doc.contains("2 new commits"));

        // Once the tree is clean, the same update is pulled (not documented twice).
        std::fs::remove_file(b.join("wip.txt")).unwrap();
        let u = check(false).run().await.unwrap().expect("update");
        assert!(u.pulled, "note: {}", u.note);
        assert_eq!(std::fs::read_to_string(b.join("readme.md")).unwrap(), "v2\n");
        assert_eq!(watch::load_updates(&git::status(&b).await.unwrap().root).len(), 1);
        // The doc file is excluded locally, so the tree stays clean.
        assert!(!git::status(&b).await.unwrap().dirty());
        assert!(check(false).run().await.unwrap().is_none());
        watch::clear_updates(&git::status(&b).await.unwrap().root);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn git_setup_detects_stack_and_keeps_secrets_out() {
        let ws = std::env::temp_dir().join(format!("cognix-setup-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(ws.join("node_modules/x")).unwrap();
        std::fs::write(ws.join("package.json"), "{}").unwrap();
        std::fs::write(ws.join("index.js"), "console.log(1)\n").unwrap();
        std::fs::write(ws.join(".env"), "API_KEY=secret\n").unwrap();
        std::fs::write(ws.join("node_modules/x/i.js"), "x").unwrap();

        let info = git::repo_info(&ws).await.unwrap();
        assert!(!info.repo && info.stacks == vec!["node".to_string()]);
        assert_eq!(info.sensitive, vec![".env".to_string()]);

        let req = git::SetupReq {
            init: true, branch: "main".into(), gitignore: true, stacks: info.stacks.clone(),
            user_name: "Test".into(), user_email: "t@example.com".into(), initial_commit: true, ..Default::default()
        };
        git::setup(&ws, &req, |_, _, _| {}).await.unwrap();
        let files = git::git(&ws, &["ls-files"]).await.unwrap();
        assert!(files.contains("index.js") && files.contains(".gitignore") && files.contains("package.json"));
        assert!(!files.contains(".env") && !files.contains("node_modules"), "committed: {files}");
        let info = git::repo_info(&ws).await.unwrap();
        assert!(info.repo && info.has_commits && info.sensitive.is_empty());
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[tokio::test]
    async fn git_flow_branches_stages_and_commits() {
        let ws = std::env::temp_dir().join(format!("cognix-git-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&ws).unwrap();
        git::init(&ws).await.unwrap();
        git::git(&ws, &["config", "user.email", "t@example.com"]).await.unwrap();
        git::git(&ws, &["config", "user.name", "Test"]).await.unwrap();
        std::fs::write(ws.join("app.rs"), "fn main() {}\n").unwrap();
        std::fs::write(ws.join("notes file.md"), "hi\n").unwrap();

        let st = git::status(&ws).await.unwrap();
        assert!(st.repo && st.branch == "main" && st.files.len() == 2 && st.files.iter().all(|f| f.untracked));

        let step = |k: &str| gitflow::Step { kind: k.into(), ai: false, ..Default::default() };
        let mut flow = gitflow::Flow { name: "t".into(), steps: vec![step("stage"), step("commit")], ..Default::default() };
        let (cfg, emit): (Config, Emitter) = (Config::default(), Arc::new(|_| {}));
        let ollama = Ollama::for_config(&cfg);
        let run = |flow: &gitflow::Flow| {
            let (ws, ollama, cfg, emit, flow) = (ws.clone(), ollama.clone(), cfg.clone(), emit.clone(), flow.clone());
            async move {
                gitflow::Runner { ws: &ws, ai: gitflow::GitAi { ollama: &ollama, config: &cfg }, emit: &emit, run_id: "r".into(), flow: &flow, reason: "test" }
                    .run()
                    .await
            }
        };
        // Committing straight to main is refused without a branch step.
        assert!(!run(&flow).await);
        assert!(git::log(&ws, 5).await.unwrap().is_empty());

        flow.steps.insert(0, step("branch"));
        assert!(run(&flow).await);
        let st = git::status(&ws).await.unwrap();
        assert!(st.branch.starts_with("cognix/"), "branch was {}", st.branch);
        assert!(!st.dirty());
        let log = git::log(&ws, 5).await.unwrap();
        assert_eq!(log.len(), 1);
        assert!(log[0].subject.starts_with("chore: checkpoint"));

        // Rename + modify shows up with the right letters.
        git::git(&ws, &["mv", "app.rs", "main.rs"]).await.unwrap();
        std::fs::write(ws.join("notes file.md"), "changed\n").unwrap();
        let st = git::status(&ws).await.unwrap();
        let renamed = st.files.iter().find(|f| f.path == "main.rs").unwrap();
        assert_eq!((renamed.x.as_str(), renamed.orig.as_deref()), ("R", Some("app.rs")));
        assert!(st.files.iter().any(|f| f.path == "notes file.md" && f.y == "M" && !f.staged));
        let _ = std::fs::remove_dir_all(&ws);
    }

    // Needs Ollama with the configured main model: cargo test warm_then_turn -- --ignored --nocapture
    #[tokio::test]
    #[ignore]
    async fn warm_then_turn() {
        let ws = std::env::var("COGNIX_TEST_WS").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
        let mut cfg = Config::load();
        cfg.workspace = Some(ws.to_string_lossy().into());
        cfg.permission_mode = "auto".into();
        let st = Arc::new(AppState { config: RwLock::new(cfg), ..Default::default() });
        let stats = Arc::new(Mutex::new(vec![]));
        let s2 = stats.clone();
        let _ = st.emit.set(Arc::new(move |e: Event| {
            if let Event::Stats { prompt_tokens, prompt_secs, load_secs, .. } = e {
                s2.lock().unwrap().push((prompt_tokens, prompt_secs, load_secs));
            }
        }));
        let t = std::time::Instant::now();
        let ctx = make_ctx(&st, "warmup", Arc::new(|_| {}), Arc::new(AtomicBool::new(false)));
        let spec = main_spec("warmup", ctx.config.model_for("main"), String::new());
        agent::warm(&ctx, &spec, vec![]).await.unwrap();
        println!("warm-up: {:.1}s", t.elapsed().as_secs_f64());
        let t = std::time::Instant::now();
        run_turn(st.clone(), "warm-test".into(), "hola".into(), "agent".into(), vec![], vec![], "new".into()).await;
        println!("turn: {:.1}s · (prompt tok, prompt s, load s) = {:?}", t.elapsed().as_secs_f64(), stats.lock().unwrap());
    }

    #[test]
    fn parses_inline_tool_calls() {
        let c = agent::parse_inline_calls("ok <tool_call>{\"name\":\"read_file\",\"arguments\":{\"path\":\"a.rs\"}}</tool_call>", true);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].function.name, "read_file");
        assert_eq!(c[0].function.arguments["path"], "a.rs");
        // A fenced or bare JSON call counts, even from native models (qwen2.5-coder answers this way).
        let fenced = "```json\n{\"name\": \"bash\", \"arguments\": \"{\\\"command\\\": \\\"ls\\\"}\"}\n```";
        assert_eq!(agent::parse_inline_calls(fenced, true)[0].function.arguments["command"], "ls");
        assert_eq!(agent::parse_inline_calls(fenced, false)[0].function.arguments["command"], "ls");
        let bare = "I'll create it.\n{\"name\": \"write_file\", \"arguments\": {\"path\": \"a.rs\", \"content\": \"fn main() {}\"}}";
        assert_eq!(agent::parse_inline_calls(bare, true)[0].function.arguments["path"], "a.rs");
        // For native models, a JSON example inside a long explanation is not a call.
        let prose = format!("{}\n{fenced}", "An example of how the tool is called. ".repeat(10));
        assert!(agent::parse_inline_calls(&prose, true).is_empty());
        assert_eq!(agent::parse_inline_calls(&prose, false).len(), 1);
        assert!(agent::parse_inline_calls("<tool_call>{\"name\":\"nope\"}</tool_call>", true).is_empty());
    }

    #[test]
    fn reads_claude_frontmatter() {
        let (fm, body) = skills::frontmatter("---\nname: demo\ndescription: >\n  Use when testing\n  things.\ntools: Read, Bash\n---\n# Body\n");
        assert_eq!(fm[0], ("name".into(), "demo".into()));
        assert_eq!(fm[1].1, "Use when testing things.");
        assert_eq!(body.trim(), "# Body");
    }

    #[test]
    fn chunks_with_overlap() {
        let text: String = (0..400).map(|i| format!("line number {i} with some words\n")).collect();
        let chunks = rag::chunk_text("f.md", &text);
        assert!(chunks.len() > 3);
        assert_eq!(chunks[0].line, 1);
        assert!(chunks[1].line < 60, "second chunk should overlap the first");
        assert!(chunks.iter().all(|c| c.text.len() < 2000));
    }

    #[test]
    fn assigns_roles_by_family() {
        let r = config::auto_assign(&[
            ("qwen3:8b".into(), 5_000),
            ("qwen2.5-coder:7b".into(), 4_700),
            ("deepseek-r1:8b".into(), 5_200),
            ("llama3.2:3b".into(), 2_000),
            ("qwen3-embedding:0.6b".into(), 600),
        ]);
        assert_eq!(r.main, "qwen3:8b");
        assert_eq!(r.coder, "qwen2.5-coder:7b");
        assert_eq!(r.reasoner, "deepseek-r1:8b");
        assert_eq!(r.fast, "llama3.2:3b");
        assert_eq!(r.embed, "qwen3-embedding:0.6b");
    }

    #[test]
    fn strips_html() {
        let t = tools::html_to_text("<html><head><title>x</title></head><body><script>bad()</script><p>Hola &amp; adiós</p></body></html>");
        assert_eq!(t, "Hola & adiós");
    }

    #[test]
    fn flags_dangerous_commands() {
        assert!(tools::dangerous("rm -rf /"));
        assert!(tools::dangerous("sudo rm -rf ~"));
        assert!(tools::dangerous("git push origin main --force"));
        assert!(!tools::dangerous("rm -rf target"));
        assert!(!tools::dangerous("cargo test && git status"));
    }
}
