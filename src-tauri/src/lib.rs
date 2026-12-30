mod agent;
mod catalog;
mod claude;
mod config;
mod events;
mod forge;
mod ollama;
mod orchestrator;
mod rag;
mod skills;
mod tools;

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
}

impl AppState {
    fn cfg(&self) -> Config {
        self.config.read().unwrap().clone()
    }
    fn ollama(&self) -> Ollama {
        Ollama::new(&self.cfg().ollama_url)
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
        ollama: Ollama::new(&cfg.ollama_url),
        emit,
        skills: Arc::new(skills::load_skills(Some(&ws))),
        templates: Arc::new(skills::load_agent_templates(Some(&ws))),
        workspace: ws,
        rag: st.rag.clone(),
        config: cfg,
        cancel,
        approvals: st.approvals.clone(),
        turn_id: turn_id.into(),
        turn_files: Mutex::new(vec![]),
    })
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

async fn run_turn(st: Arc<AppState>, session_id: String, text: String, mode: String, images: Vec<String>) {
    let cfg = st.cfg();
    let emit = st.emitter();
    let cancel = Arc::new(AtomicBool::new(false));
    *st.cancel.lock().unwrap() = cancel.clone();
    let turn_id = format!("t{}", &uuid::Uuid::new_v4().simple().to_string()[..10]);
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

    let history = st.histories.lock().unwrap().get(&session_id).cloned().unwrap_or_default();
    let work = async {
        match mode.as_str() {
            "swarm" => orchestrator::swarm(ctx.clone(), content.clone(), history.clone())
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
            for m in msgs.iter_mut() {
                m.images.clear();
                if m.role == "tool" && m.content.len() > 4000 {
                    m.content = agent::clip(&m.content, 4000);
                }
            }
            st.histories.lock().unwrap().insert(session_id.clone(), msgs);
            (true, None)
        }
        Err(e) => (false, Some(e.to_string())),
    };
    emit(Event::TurnEnd { session_id, turn_id, ok, error });
}

#[tauri::command]
async fn send_message(state: S<'_>, session_id: String, text: String, mode: String, images: Option<Vec<String>>) -> R<()> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn(run_turn(st, session_id, text, mode, images.unwrap_or_default()));
    Ok(())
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

#[tauri::command]
fn cancel_turn(state: S<'_>) {
    state.cancel.lock().unwrap().store(true, Ordering::Relaxed);
    state.approvals.deny_all();
}

#[tauri::command]
fn respond_approval(state: S<'_>, id: String, decision: String, tool: Option<String>) {
    state.approvals.respond(&id, &decision, tool.as_deref());
}

#[tauri::command]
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

#[tauri::command]
fn undo_depth(state: S<'_>, session_id: String) -> usize {
    state.undo.lock().unwrap().get(&session_id).map_or(0, |v| v.len())
}

// ───────────────────────────── sessions ─────────────────────────────

fn sessions_dir() -> PathBuf {
    let d = home().join("sessions");
    let _ = std::fs::create_dir_all(&d);
    d
}

#[tauri::command]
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

#[tauri::command]
fn save_session(state: S<'_>, id: String, title: String, ui: Value) -> R<()> {
    let history = state.histories.lock().unwrap().get(&id).cloned().unwrap_or_default();
    let v = json!({
        "id": id, "title": title, "updated": chrono::Local::now().to_rfc3339(),
        "workspace": state.workspace(), "history": history, "ui": ui,
    });
    err(std::fs::write(sessions_dir().join(format!("{id}.json")), v.to_string()).map_err(Into::into))
}

#[tauri::command]
fn load_session(state: S<'_>, id: String) -> R<Value> {
    let t = std::fs::read_to_string(sessions_dir().join(format!("{id}.json"))).map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&t).map_err(|e| e.to_string())?;
    let history: Vec<Message> = serde_json::from_value(v["history"].clone()).unwrap_or_default();
    state.histories.lock().unwrap().insert(id, history);
    Ok(v["ui"].clone())
}

#[tauri::command]
fn delete_session(state: S<'_>, id: String) {
    state.histories.lock().unwrap().remove(&id);
    let _ = std::fs::remove_file(sessions_dir().join(format!("{id}.json")));
}

#[tauri::command]
fn clear_session(state: S<'_>, id: String) {
    state.histories.lock().unwrap().remove(&id);
}

// ───────────────────────────── config & models ─────────────────────────────

#[tauri::command]
fn get_config(state: S<'_>) -> Config {
    state.cfg()
}

#[tauri::command]
fn save_config(state: S<'_>, config: Config) -> R<Config> {
    err(config.save())?;
    *state.config.write().unwrap() = config.clone();
    Ok(config)
}

#[tauri::command]
fn set_workspace(state: S<'_>, path: String) -> R<Config> {
    let mut c = state.cfg();
    c.workspace = Some(path);
    save_config(state, c)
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
    save_config(state, c)
}

#[tauri::command]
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

#[tauri::command]
fn list_skills(state: S<'_>) -> Vec<skills::Skill> {
    skills::load_skills(Some(&state.workspace()))
}

#[tauri::command]
fn list_agent_templates(state: S<'_>) -> Vec<skills::AgentTemplate> {
    skills::load_agent_templates(Some(&state.workspace()))
}

#[tauri::command]
fn read_text(path: String) -> R<String> {
    std::fs::read_to_string(path).map_err(|e| e.to_string())
}

#[tauri::command]
fn create_skill(state: S<'_>, name: String, description: String, instructions: String, scope: String) -> R<String> {
    let dir = if scope == "project" { state.workspace().join(".cognix/skills") } else { skills::cognix_skills_dir() };
    err(skills::create_skill(&dir, &name, &description, &instructions)).map(|p| p.to_string_lossy().into())
}

#[tauri::command]
fn delete_skill(path: String) -> R<()> {
    let p = PathBuf::from(&path);
    let allowed = p.starts_with(skills::cognix_skills_dir()) || path.contains("/.cognix/skills/");
    if !allowed {
        return Err("Only Cognix skills can be deleted here; Claude Code skills are left untouched.".into());
    }
    std::fs::remove_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())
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

#[tauri::command]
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

#[tauri::command]
fn rag_delete(state: S<'_>, name: String) -> R<()> {
    err(state.rag.delete(&name))
}

// ───────────────────────────── forge ─────────────────────────────

#[tauri::command]
async fn forge_detect() -> forge::Backends {
    forge::detect().await
}

#[tauri::command]
fn forge_datasets() -> Vec<forge::DatasetInfo> {
    forge::list_datasets()
}

#[tauri::command]
fn forge_examples(name: String) -> Vec<Value> {
    forge::read_examples(&name).into_iter().take(50).collect()
}

#[tauri::command]
async fn forge_synthesize(state: S<'_>, name: String, collection: String, model: Option<String>, system: String, max_chunks: usize, pairs: usize) -> R<forge::DatasetInfo> {
    let m = model.filter(|m| !m.is_empty()).unwrap_or_else(|| state.cfg().model_for("main"));
    err(forge::synthesize(&state.ollama(), &state.rag, &state.emitter(), &name, &collection, &m, &system, max_chunks, pairs, state.cfg().num_ctx).await)
}

#[tauri::command]
fn forge_import_jsonl(name: String, path: String) -> R<forge::DatasetInfo> {
    err(forge::import_jsonl(&name, &path))
}

#[tauri::command]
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

#[tauri::command]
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
        .manage(state)
        .setup(|app| {
            let handle = app.handle().clone();
            let st = app.state::<Arc<AppState>>();
            let _ = st.emit.set(Arc::new(move |e: Event| {
                let _ = handle.emit("cognix", &e);
            }));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            send_message, warm_up, cancel_turn, respond_approval, undo_last_turn, undo_depth,
            list_sessions, save_session, load_session, delete_session, clear_session,
            get_config, save_config, set_workspace, ollama_status, claude_status, model_capabilities, auto_assign_roles,
            model_catalog, pull_model, delete_model,
            list_skills, list_agent_templates, read_text, create_skill, delete_skill, draft_skill,
            rag_list, rag_index, rag_search, rag_delete,
            forge_detect, forge_datasets, forge_examples, forge_synthesize, forge_import_jsonl, forge_add_example,
            forge_bake, forge_train, forge_export, forge_import_model,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Cognix");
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
        if let Ok(tags) = Ollama::new(&cfg.ollama_url).tags().await {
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
    run_turn(st, "cli".into(), prompt, mode, vec![]).await;
    if ok.load(Ordering::Relaxed) { 0 } else { 1 }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        run_turn(st.clone(), "warm-test".into(), "hola".into(), "agent".into(), vec![]).await;
        println!("turn: {:.1}s · (prompt tok, prompt s, load s) = {:?}", t.elapsed().as_secs_f64(), stats.lock().unwrap());
    }

    #[test]
    fn parses_inline_tool_calls() {
        let c = agent::parse_inline_calls("ok <tool_call>{\"name\":\"read_file\",\"arguments\":{\"path\":\"a.rs\"}}</tool_call>", true);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].function.name, "read_file");
        assert_eq!(c[0].function.arguments["path"], "a.rs");
        // Fenced JSON only counts for non-native models, and unknown tools are ignored.
        let fenced = "```json\n{\"name\": \"bash\", \"arguments\": \"{\\\"command\\\": \\\"ls\\\"}\"}\n```";
        assert_eq!(agent::parse_inline_calls(fenced, true).len(), 0);
        let c = agent::parse_inline_calls(fenced, false);
        assert_eq!(c[0].function.arguments["command"], "ls");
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
