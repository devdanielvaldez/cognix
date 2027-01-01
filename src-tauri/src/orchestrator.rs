//! Multi-model strategies on top of the single-agent loop:
//! - Swarm: an Architect model designs a DAG of specialized agents, they run
//!   (in parallel where dependencies allow), a Reviewer verifies, fixers repair,
//!   and a Synthesizer writes the final answer. With `claude_plan`, Claude Code is the
//!   Architect: it owns the code organization (it lays out the folders and skeleton files and
//!   the local agents fill them in), reviews the real diff, and takes over steps the local agents
//!   fail twice. A step counts as done only when its files changed and its check command passes.
//! - Council: several models answer independently; a judge fuses the best answer.

use crate::agent::{self, clip, AgentSpec, Ctx};
use crate::events::Event;
use crate::ollama::Message;
use crate::tools;
use anyhow::Result;
use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Step {
    pub id: String,
    pub title: String,
    pub agent_name: String,
    pub role: String,
    #[serde(default)]
    pub model_role: String,
    #[serde(default)]
    pub instructions: String,
    pub task: String,
    #[serde(default)]
    pub depends_on: Vec<String>,
    /// Files the step must change; a step that leaves them untouched did not do its work.
    #[serde(default)]
    pub files: Vec<String>,
    /// Shell command that exits 0 only when the step is done.
    #[serde(default)]
    pub check: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Plan {
    #[serde(default)]
    pub analysis: String,
    /// The layout and conventions every agent follows (where code goes, naming, module boundaries).
    #[serde(default)]
    pub structure: String,
    pub steps: Vec<Step>,
}

fn plan_schema() -> Value {
    let s = json!({ "type": "string" });
    json!({
        "type": "object",
        "properties": {
            "analysis": s,
            "structure": s,
            "steps": { "type": "array", "items": { "type": "object", "properties": {
                "id": s, "title": s, "agent_name": s, "role": s,
                "model_role": { "type": "string", "enum": ["coder", "reasoner", "fast", "main"] },
                "instructions": s, "task": s,
                "depends_on": { "type": "array", "items": s },
                "files": { "type": "array", "items": s },
                "check": s
            }, "required": ["id", "title", "agent_name", "role", "model_role", "instructions", "task", "depends_on", "files", "check"] } }
        },
        "required": ["analysis", "structure", "steps"]
    })
}

pub fn history_digest(history: &[Message]) -> String {
    history
        .iter()
        .filter(|m| (m.role == "user" || m.role == "assistant") && !m.content.trim().is_empty())
        .rev()
        .take(6)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .map(|m| format!("{}: {}", m.role, clip(&m.content, 1200)))
        .collect::<Vec<_>>()
        .join("\n")
}

fn workspace_overview(ctx: &Ctx) -> String {
    let mut rows = vec![];
    for e in ignore::WalkBuilder::new(&ctx.workspace).max_depth(Some(2)).build().flatten().skip(1).take(120) {
        if let Ok(r) = e.path().strip_prefix(&ctx.workspace) {
            let dir = e.file_type().map_or(false, |t| t.is_dir());
            rows.push(format!("{}{}", r.display(), if dir { "/" } else { "" }));
        }
    }
    rows.join("\n")
}

fn root_spec(ctx: &Ctx, name: &str, role: &str) -> AgentSpec {
    AgentSpec {
        id: ctx.turn_id.clone(),
        name: name.into(),
        role: role.into(),
        model: String::new(),
        system_extra: String::new(),
        task: String::new(),
        tools: Some(vec![]),
        depth: 0,
        parent: None,
        primary: false,
    }
}

fn start_root(ctx: &Ctx, name: &str, role: &str, task: &str) {
    (ctx.emit)(Event::AgentStart {
        turn_id: ctx.turn_id.clone(),
        agent_id: ctx.turn_id.clone(),
        parent_id: None,
        name: name.into(),
        role: role.into(),
        model: "multi-model".into(),
        task: clip(task, 600),
        primary: false,
    });
}

fn phase(ctx: &Ctx, phase: &str, detail: &str) {
    (ctx.emit)(Event::Phase { turn_id: ctx.turn_id.clone(), phase: phase.into(), detail: detail.into() });
}

/// `resume`: the plan and finished steps of a stopped Swarm; planning is skipped and only the
/// steps that did not finish run.
pub async fn swarm(ctx: Arc<Ctx>, goal: String, history: Vec<Message>, claude_plan: bool, resume: Option<(Plan, HashMap<String, String>)>) -> Result<String> {
    let role = if claude_plan { "Claude Code plans, local agents build" } else { "orchestrator" };
    start_root(&ctx, "Swarm", role, &goal);
    let root = root_spec(&ctx, "Swarm", role);
    let out = swarm_inner(&ctx, &root, &goal, &history, claude_plan, resume).await;
    (ctx.emit)(Event::AgentEnd {
        agent_id: root.id.clone(),
        ok: out.is_ok(),
        summary: out.as_ref().map(|s| clip(s, 300)).unwrap_or_else(|e| e.to_string()),
    });
    out
}

/// A note for the history of a stopped Swarm: what finished and what is left.
pub fn progress_note(plan: &Plan, results: &HashMap<String, String>) -> String {
    let mut out = String::from("Plan progress:\n");
    for s in &plan.steps {
        let status = match results.get(&s.id) {
            Some(r) if !r.starts_with("FAILED") => format!("done: {}", clip(r, 600)),
            Some(r) => clip(r, 300),
            None => "not finished".into(),
        };
        out.push_str(&format!("- {} {} — {status}\n", s.id, s.title));
    }
    out
}

async fn swarm_inner(ctx: &Arc<Ctx>, root: &AgentSpec, goal: &str, history: &[Message], claude_plan: bool, resume: Option<(Plan, HashMap<String, String>)>) -> Result<String> {
    let (plan, results) = match resume {
        Some((plan, mut results)) => {
            phase(ctx, "plan", "Continuing the stopped plan");
            results.retain(|_, r| !r.starts_with("FAILED"));
            (ctx.emit)(Event::Plan { agent_id: root.id.clone(), plan: serde_json::to_value(&plan)? });
            for id in results.keys() {
                (ctx.emit)(Event::StepStatus { step_id: id.clone(), status: "done".into(), agent_id: None });
            }
            (plan, results)
        }
        None => (make_plan(ctx, root, goal, history, claude_plan).await?, HashMap::new()),
    };
    *ctx.swarm.lock().unwrap() = Some((plan.clone(), results.clone()));
    run_plan(ctx, root, goal, claude_plan, plan, results).await
}

async fn make_plan(ctx: &Arc<Ctx>, root: &AgentSpec, goal: &str, history: &[Message], claude_plan: bool) -> Result<Plan> {
    // 1. Plan
    phase(ctx, "plan", if claude_plan { "Claude Code is planning the work for the local agents" } else { "Architect is designing the agent team" });
    let planner_model = if claude_plan { "Claude Code".to_string() } else { ctx.config.model_for("planner") };
    let planner_id = format!("{}-architect", root.id);
    (ctx.emit)(Event::AgentStart {
        turn_id: ctx.turn_id.clone(),
        agent_id: planner_id.clone(),
        parent_id: Some(root.id.clone()),
        name: "Architect".into(),
        role: "plans the work and designs specialized agents".into(),
        model: planner_model.clone(),
        task: clip(goal, 600),
        primary: false,
    });
    let skills_hint: Vec<String> = crate::skills::rank(&ctx.skills, goal, 8, |s| (s.name.clone(), s.description.clone()))
        .into_iter()
        .map(|s| format!("- {}: {}", s.name, clip(&s.description, 140)))
        .collect();
    let sys = format!(
        "You are the Architect of a team of local AI agents. Decompose the user's goal into 1-6 coarse steps. \
         For each step, design a specialized agent: a name, an expert role, precise instructions, and a self-contained task \
         (agents cannot see the conversation — include every detail they need: file paths, requirements, constraints). \
         Use depends_on to order steps; steps without dependencies on each other may run in parallel. \
         model_role: coder = writes/edits code, reasoner = design/analysis/debugging, fast = quick lookups/summaries, main = general. \
         Simple goals need ONE step. Prefer fewer, larger steps. Write tasks in the user's language. \
         structure: the folder layout and conventions all agents follow. files: the files each step must change. \
         check: a shell command that exits 0 only when the step is done (empty if there is none).\n\n\
         Workspace: {}\nFiles:\n{}\n\nRelevant skills agents can load with use_skill:\n{}\n\n{}",
        ctx.workspace.display(),
        workspace_overview(ctx),
        if skills_hint.is_empty() { "(none)".into() } else { skills_hint.join("\n") },
        agent::project_memory(&ctx.workspace),
    );
    let user = format!("Recent conversation:\n{}\n\nGoal:\n{}", history_digest(history), goal);
    let messages = [Message::system(sys), Message::user(user)];
    let plan_v = if claude_plan {
        // Claude Code lays out the structure itself unless the user declines edits (or plan mode).
        let scaffold = tools::approve(ctx, root, "claude_code", &json!({ "task": "Set up the folder structure and skeleton files, then plan the work", "allow_edits": true })).await;
        // If Claude Code declines or fails, the local Architect plans instead and the turn goes on.
        match plan_with_claude(ctx, goal, history, scaffold).await {
            Err(e) if !ctx.cancelled() => {
                phase(ctx, "plan", &format!("Claude Code did not plan ({}); the local Architect takes over", clip(&e.to_string(), 200)));
                agent::stream_json(&ctx, &planner_id, &ctx.config.model_for("planner"), &messages, plan_schema(), 0.2).await
            }
            r => r,
        }
    } else {
        agent::stream_json(&ctx, &planner_id, &planner_model, &messages, plan_schema(), 0.2).await
    };
    if ctx.cancelled() {
        anyhow::bail!("cancelled");
    }
    let mut plan: Plan = match plan_v.and_then(|v| Ok(serde_json::from_value::<Plan>(v)?)) {
        Ok(p) if !p.steps.is_empty() => p,
        other => {
            let why = other.err().map(|e| e.to_string()).unwrap_or_else(|| "empty plan".into());
            (ctx.emit)(Event::Token { agent_id: planner_id.clone(), text: format!("Planner fallback ({why}); using a single generalist agent.") });
            Plan {
                analysis: "Single-step fallback plan".into(),
                steps: vec![Step {
                    id: "s1".into(),
                    title: "Complete the goal".into(),
                    agent_name: "Generalist".into(),
                    role: "senior software engineer".into(),
                    model_role: "main".into(),
                    instructions: String::new(),
                    task: goal.into(),
                    depends_on: vec![],
                    files: vec![],
                    check: String::new(),
                }],
                structure: String::new(),
            }
        }
    };
    plan.steps.truncate(8);
    if !plan.analysis.is_empty() {
        (ctx.emit)(Event::Token { agent_id: planner_id.clone(), text: plan.analysis.clone() });
    }
    if !plan.structure.is_empty() {
        (ctx.emit)(Event::Token { agent_id: planner_id.clone(), text: format!("\n\n**Structure**\n{}", plan.structure) });
    }
    (ctx.emit)(Event::Plan { agent_id: root.id.clone(), plan: serde_json::to_value(&plan)? });
    (ctx.emit)(Event::AgentEnd { agent_id: planner_id, ok: true, summary: format!("{} steps", plan.steps.len()) });
    Ok(plan)
}

async fn run_plan(ctx: &Arc<Ctx>, root: &AgentSpec, goal: &str, claude_plan: bool, plan: Plan, mut results: HashMap<String, String>) -> Result<String> {
    // 2. Execute the DAG (steps already in `results` finished before a stop)
    let mut pending: Vec<Step> = plan.steps.iter().filter(|s| !results.contains_key(&s.id)).cloned().collect();
    phase(ctx, "execute", &format!("Running {} agents", pending.len()));
    let ids: Vec<String> = pending.iter().map(|s| s.id.clone()).collect();
    while !pending.is_empty() {
        if ctx.cancelled() {
            anyhow::bail!("cancelled");
        }
        let (mut ready, rest): (Vec<Step>, Vec<Step>) = pending
            .into_iter()
            .partition(|s| s.depends_on.iter().all(|d| results.contains_key(d) || !ids.contains(d)));
        pending = rest;
        if ready.is_empty() {
            ready.push(pending.remove(0)); // break dependency cycles
        }
        for batch in ready.chunks(ctx.config.max_parallel.max(1)) {
            let futs = batch.iter().map(|step| {
                let deps: String = step
                    .depends_on
                    .iter()
                    .filter_map(|d| results.get(d).map(|r| format!("## Result of step {d}\n{}", clip(r, 3500))))
                    .collect::<Vec<_>>()
                    .join("\n\n");
                run_step_escalating(ctx.clone(), root.id.clone(), goal.to_string(), plan.structure.clone(), step.clone(), deps, claude_plan)
            });
            for (step, res) in batch.iter().zip(join_all(futs).await) {
                let text = match res {
                    Ok(t) => t,
                    Err(e) if e.to_string() == "cancelled" => anyhow::bail!("cancelled"),
                    Err(e) => format!("FAILED: {e}"),
                };
                results.insert(step.id.clone(), text);
            }
            *ctx.swarm.lock().unwrap() = Some((plan.clone(), results.clone()));
        }
    }
    let report: String = plan
        .steps
        .iter()
        .map(|s| format!("## {} — {} ({})\n{}", s.id, s.title, s.agent_name, clip(results.get(&s.id).map(String::as_str).unwrap_or(""), 4000)))
        .collect::<Vec<_>>()
        .join("\n\n");

    // 3. Verify & repair. With Claude Code, it reviews the real diff; local agents apply the fixes
    // and Claude Code only steps in for what is still broken after the last round.
    let mut review_notes = String::new();
    if ctx.config.permission_mode != "plan" {
        let rounds = ctx.config.verify_rounds();
        let mut passed = true;
        let mut verdict = String::new();
        for round in 0..rounds {
            phase(ctx, "verify", &format!("{} checking the work (round {})", if claude_plan { "Claude Code is" } else { "Reviewer" }, round + 1));
            let task = format!(
                "Goal:\n{goal}\n\nProject structure:\n{}\n\nWhat the agents report they did (not verified):\n{report}{review_notes}\n\nActual changes on disk:\n{}",
                if plan.structure.is_empty() { "(not specified)" } else { &plan.structure },
                turn_changes(ctx)
            );
            let claude_verdict = if claude_plan { review_with_claude(ctx, &task).await.ok() } else { None };
            verdict = match claude_verdict {
                Some(v) => v,
                None => {
                    let reviewer = AgentSpec {
                        id: format!("{}-review{}", root.id, round),
                        name: "Reviewer".into(),
                        role: "strict QA engineer who verifies work against the goal".into(),
                        model: ctx.config.model_for("judge"),
                        system_extra: REVIEW_RULES.into(),
                        task: task.clone(),
                        tools: Some(tools::READ_ONLY.iter().map(|s| s.to_string()).chain(["bash".to_string()]).collect()),
                        depth: 1,
                        parent: Some(root.id.clone()),
                        primary: false,
                    };
                    agent::run_agent(ctx.clone(), reviewer, vec![Message::user(task)]).await?.text
                }
            };
            passed = !verdict.to_uppercase().contains("VERDICT: FAIL");
            review_notes.push_str(&format!("\n\n## Review round {}\n{}", round + 1, clip(&verdict, 3000)));
            if passed || round + 1 == rounds && claude_plan {
                break;
            }
            phase(ctx, "repair", "Fixer is addressing review issues");
            let fixer = AgentSpec {
                id: format!("{}-fix{}", root.id, round),
                name: "Fixer".into(),
                role: "senior engineer who resolves review findings".into(),
                model: ctx.config.model_for("coder"),
                system_extra: "Fix every issue listed by the reviewer with edit_file/write_file, keeping to the project structure. Verify your fixes.".into(),
                task: format!("Goal:\n{goal}\n\nProject structure:\n{}\n\nReviewer findings to fix:\n{verdict}", plan.structure),
                tools: None,
                depth: 1,
                parent: Some(root.id.clone()),
                primary: false,
            };
            let task = fixer.task.clone();
            let fixed = agent::run_agent(ctx.clone(), fixer, vec![Message::user(task)]).await?.text;
            review_notes.push_str(&format!("\n\n## Fixes round {}\n{}", round + 1, clip(&fixed, 3000)));
        }
        if !passed && claude_plan {
            phase(ctx, "escalate", "Issues remain after review; Claude Code is fixing them");
            let task = format!("A team of local agents worked on this goal and a review found issues they did not resolve. Fix them and verify.\n\nGoal:\n{goal}\n\nReview findings:\n{verdict}");
            let out = claude_agent(ctx, format!("{}-claude-fix", root.id), Some(root.id.clone()), task).await;
            review_notes.push_str(&format!("\n\n## Claude Code fixes\n{}", clip(&out.content, 3000)));
        }
    }

    // 4. Synthesize
    phase(ctx, "synthesize", "Writing the final answer");
    let synth = AgentSpec {
        id: format!("{}-final", root.id),
        name: "Synthesizer".into(),
        role: "final answer".into(),
        model: ctx.config.model_for("main"),
        system_extra: String::new(),
        task: goal.to_string(),
        tools: Some(vec![]),
        depth: 1,
        parent: Some(root.id.clone()),
        primary: true,
    };
    agent::complete(
        ctx,
        &synth,
        vec![
            Message::system("You write the final response to the user for a team of agents. Summarize what was done (files changed, results, how to run/verify), give the answer they asked for, and flag open issues honestly. Use the user's language and Markdown. The verified facts come from the file system and the check commands; where an agent report contradicts them, the facts win. Only name files listed there as changed, and never claim a check passed unless it says so."),
            Message::user(format!("User goal:\n{goal}\n\nVerified facts:\n{}\n\nAgent reports:\n{report}{review_notes}", facts(ctx, &results))),
        ],
    )
    .await
}

/// Ask Claude Code (read-only) for the plan. It can read the repo, so the steps name real files and
/// are spelled out for small local models.
async fn plan_with_claude(ctx: &Arc<Ctx>, goal: &str, history: &[Message], scaffold: bool) -> Result<Value> {
    let role = if scaffold { SCAFFOLD } else { "Inspect the code as needed, but do not edit anything." };
    let prompt = format!(
        "You are the Architect for a team of SMALL local models (4-8B parameters, running on CPU) that will do the actual \
         coding in this repository. {role} Each step is executed by a separate \
         local agent that cannot see this conversation or the other steps and has limited reasoning, so every task must be \
         precise and self-contained: exact file paths, the functions or sections to change, what the change is (include short \
         code snippets for anything non-obvious) and a command that verifies it. Prefer 1-6 steps that touch one or two files \
         each. Use depends_on to order steps. model_role: coder = writes/edits code, reasoner = analysis/debugging, \
         fast = quick lookups, main = general. Write tasks in the user's language. In `structure`, describe the folder \
         layout and conventions (where each kind of code goes, naming, module boundaries) every agent must follow. For each \
         step, list in `files` the files it must change and in `check` a shell command that exits 0 only when the step is \
         done (a focused build or test; empty only when nothing can be checked).\n\n\
         Your final message must be ONLY a JSON object, without prose or code fences, matching this JSON Schema:\n{}\n\n\
         Recent conversation:\n{}\n\nGoal:\n{}",
        plan_schema(),
        history_digest(history),
        goal
    );
    let (emit, turn_id) = (ctx.emit.clone(), ctx.turn_id.clone());
    let progress = move |detail: String| emit(Event::Phase { turn_id: turn_id.clone(), phase: "claude".into(), detail: format!("Claude Code · {detail}") });
    let out = crate::claude::run(&ctx.config, &ctx.workspace, &prompt, scaffold, &progress).await?;
    if !out.ok {
        anyhow::bail!("Claude Code could not plan: {}", clip(&out.answer, 300));
    }
    match (out.answer.find('{'), out.answer.rfind('}')) {
        (Some(a), Some(b)) if b > a => Ok(serde_json::from_str(&out.answer[a..=b])?),
        _ => anyhow::bail!("Claude Code did not return a JSON plan"),
    }
}

const SCAFFOLD: &str = "You own the code organization. Before planning, set up the structure yourself: create the folders \
    and skeleton files the work needs (module wiring such as mod declarations, exports and imports; types and data structures; \
    function signatures with stub bodies such as todo!(), raise NotImplementedError or throw new Error('TODO'); manifest and \
    config entries), so the project builds and every piece has an obvious home. Follow the conventions already in the repo. \
    Do NOT implement the logic: the local agents fill in the stubs, each step completing one or two of your files.";

const REVIEW_RULES: &str = "Inspect the actual files and run builds/tests with bash where possible. Do not modify files. \
    Judge the actual changes, not the agents' reports: work they claim but that is not on disk is missing. \
    End your report with a line `VERDICT: PASS` or `VERDICT: FAIL`, followed by a numbered list of concrete issues to fix, \
    each naming the file and the exact change, precise enough for a small local model.";

/// Claude Code reviews the turn read-only. Errors (limits, budget) fall back to the local reviewer.
async fn review_with_claude(ctx: &Arc<Ctx>, task: &str) -> Result<String> {
    let prompt = format!("You are the reviewer for a team of small local models that just worked in this repository, following a structure you designed. {REVIEW_RULES}\n\n{task}");
    let (emit, turn_id) = (ctx.emit.clone(), ctx.turn_id.clone());
    let progress = move |detail: String| emit(Event::Phase { turn_id: turn_id.clone(), phase: "claude".into(), detail: format!("Claude Code · {detail}") });
    let out = crate::claude::run(&ctx.config, &ctx.workspace, &prompt, false, &progress).await?;
    if !out.ok {
        anyhow::bail!("Claude Code could not review: {}", clip(&out.answer, 300));
    }
    Ok(out.answer)
}

/// Diffs of the files the local agents changed this turn (Cognix checkpoints each one before the
/// first write). Claude Code's own edits are not checkpointed, so they are not listed here.
fn turn_changes(ctx: &Ctx) -> String {
    let files = ctx.turn_files.lock().unwrap().clone();
    if files.is_empty() {
        return "(the local agents changed no files)".into();
    }
    let mut out = String::new();
    for (path, before) in files {
        let rel = path.strip_prefix(&ctx.workspace).unwrap_or(&path).display().to_string();
        let after = std::fs::read_to_string(&path).unwrap_or_default();
        out.push_str(&tools::diff(&rel, before.as_deref().unwrap_or(""), &after));
        if out.len() > 40_000 {
            out = clip(&out, 40_000);
            out.push_str("\n(diff truncated; read the files for the rest)");
            break;
        }
    }
    out
}

/// What the final answer may claim: files that really changed and how each step's check ended.
fn facts(ctx: &Ctx, results: &HashMap<String, String>) -> String {
    let files: Vec<String> = ctx.turn_files.lock().unwrap().iter().map(|(p, _)| p.strip_prefix(&ctx.workspace).unwrap_or(p).display().to_string()).collect();
    let mut out = format!("Files changed by the local agents: {}\n", if files.is_empty() { "none".into() } else { files.join(", ") });
    let mut ids: Vec<&String> = results.keys().collect();
    ids.sort();
    for id in ids {
        let r = &results[id];
        let status = if r.starts_with("FAILED") { "failed" } else { "done" };
        let check = r.lines().rev().find(|l| l.starts_with("[check ")).unwrap_or("");
        out.push_str(&format!("- step {id}: {status} {check}\n"));
    }
    out
}

fn snapshot(ctx: &Ctx, files: &[String]) -> Vec<Option<String>> {
    files.iter().map(|f| std::fs::read_to_string(ctx.workspace.join(f)).ok()).collect()
}

/// The step's objective check, no model involved: its files changed and its check command passes.
async fn gate(ctx: &Arc<Ctx>, agent_id: &str, step: &Step, before: &[Option<String>]) -> Result<String> {
    if !step.files.is_empty() && snapshot(ctx, &step.files) == before {
        anyhow::bail!("none of the files this step had to change were modified ({}). Apply the changes with write_file/edit_file.", step.files.join(", "));
    }
    let cmd = step.check.trim();
    if cmd.is_empty() {
        return Ok(String::new());
    }
    let spec = AgentSpec {
        id: agent_id.into(),
        name: "Check".into(),
        role: String::new(),
        model: String::new(),
        system_extra: String::new(),
        task: String::new(),
        tools: Some(vec!["bash".into()]),
        depth: 1,
        parent: None,
        primary: false,
    };
    let args = json!({ "command": cmd, "timeout_secs": 600 });
    let call_id = uuid::Uuid::new_v4().to_string();
    (ctx.emit)(Event::ToolCall { agent_id: agent_id.into(), call_id: call_id.clone(), name: "bash".into(), args: args.clone() });
    let out = tools::execute(ctx, &spec, "bash", &args).await;
    (ctx.emit)(Event::ToolResult { agent_id: agent_id.into(), call_id, ok: out.ok, output: clip(&out.content, 8000), diff: None });
    if !out.ok {
        let tail: String = out.content.chars().rev().take(1500).collect::<Vec<_>>().into_iter().rev().collect();
        anyhow::bail!("the check `{cmd}` failed:\n{tail}");
    }
    Ok(format!("\n\n[check `{cmd}` passed]"))
}

/// Run Claude Code as its own agent in the stream: one `claude_code` call, so approvals, live
/// progress and the report look the same as an escalation from a local agent.
pub async fn claude_agent(ctx: &Arc<Ctx>, id: String, parent: Option<String>, task: String) -> tools::ToolOut {
    let model = if ctx.config.claude_model.trim().is_empty() { "Claude Code".to_string() } else { ctx.config.claude_model.trim().to_string() };
    let spec = AgentSpec {
        id: id.clone(),
        name: "Claude Code".into(),
        role: "cloud coding agent".into(),
        model: model.clone(),
        system_extra: String::new(),
        task: task.clone(),
        tools: Some(vec!["claude_code".into()]),
        depth: 1,
        parent: parent.clone(),
        primary: false,
    };
    (ctx.emit)(Event::AgentStart {
        turn_id: ctx.turn_id.clone(),
        agent_id: id.clone(),
        parent_id: parent,
        name: spec.name.clone(),
        role: spec.role.clone(),
        model,
        task: clip(&task, 600),
        primary: false,
    });
    let args = json!({ "task": task });
    let call_id = uuid::Uuid::new_v4().to_string();
    (ctx.emit)(Event::ToolCall { agent_id: id.clone(), call_id: call_id.clone(), name: "claude_code".into(), args: args.clone() });
    let out = tools::execute(ctx, &spec, "claude_code", &args).await;
    (ctx.emit)(Event::ToolResult { agent_id: id.clone(), call_id, ok: out.ok, output: clip(&out.content, 8000), diff: None });
    (ctx.emit)(Event::AgentEnd { agent_id: id, ok: out.ok, summary: clip(&out.content, 400) });
    out
}

/// With `escalate`, a step the local agent fails is retried once locally, then handed to Claude Code.
async fn run_step_escalating(ctx: Arc<Ctx>, parent: String, goal: String, structure: String, step: Step, deps: String, escalate: bool) -> Result<String> {
    let mut last = match run_step(ctx.clone(), parent.clone(), goal.clone(), structure.clone(), step.clone(), deps.clone(), 0, String::new()).await {
        Err(e) if escalate && e.to_string() != "cancelled" => e,
        r => return r,
    };
    phase(&ctx, "retry", &format!("{} failed; retrying locally", step.title));
    let note = format!("\nA previous attempt at this step failed with: {}\nTake a different approach.", clip(&last.to_string(), 2000));
    last = match run_step(ctx.clone(), parent.clone(), goal.clone(), structure.clone(), step.clone(), deps.clone(), 1, note).await {
        Err(e) if e.to_string() != "cancelled" => e,
        r => return r,
    };
    phase(&ctx, "escalate", &format!("{} failed twice; handing it to Claude Code", step.title));
    let task = format!(
        "A local agent failed twice at this step of a larger goal (last error: {}). Complete the step.\n\n\
         Overall goal: {goal}\n\nStep — {}:\n{}\n{}",
        clip(&last.to_string(), 500),
        step.title,
        step.task,
        if deps.is_empty() { String::new() } else { format!("\nResults from earlier steps:\n{deps}") }
    );
    let task = if step.check.trim().is_empty() { task } else { format!("{task}\n\nThe step is done when `{}` exits 0.", step.check.trim()) };
    let id = format!("{}-{}-claude", parent, crate::skills::slug(&step.id));
    // Files the local attempts may have changed already count as the baseline for Claude's attempt.
    let before = snapshot(&ctx, &step.files);
    let out = claude_agent(&ctx, id.clone(), Some(parent), task).await;
    let r = if out.ok { gate(&ctx, &id, &step, &before).await.map(|c| format!("{}{c}", out.content)) } else { Err(anyhow::anyhow!(out.content)) };
    (ctx.emit)(Event::StepStatus { step_id: step.id.clone(), status: if r.is_ok() { "done" } else { "failed" }.into(), agent_id: None });
    r
}

async fn run_step(ctx: Arc<Ctx>, parent: String, goal: String, structure: String, step: Step, deps: String, attempt: usize, note: String) -> Result<String> {
    (ctx.emit)(Event::StepStatus { step_id: step.id.clone(), status: "running".into(), agent_id: None });
    let mut id = format!("{}-{}", parent, crate::skills::slug(&step.id));
    if attempt > 0 {
        id.push_str(&format!("-r{attempt}"));
    }
    let spec = AgentSpec {
        id: id.clone(),
        name: step.agent_name.clone(),
        role: step.role.clone(),
        model: ctx.config.model_for(if step.model_role.is_empty() { "main" } else { &step.model_role }),
        system_extra: step.instructions.clone(),
        task: format!(
            "Overall goal (for context): {goal}\n\nYour step — {}:\n{}\n{}{}{}{}{note}",
            step.title,
            step.task,
            if deps.is_empty() { String::new() } else { format!("\nResults from earlier steps:\n{deps}") },
            if structure.trim().is_empty() { String::new() } else { format!("\nProject structure (set by the Architect; follow it, and don't add files or folders outside it):\n{}\n", structure.trim()) },
            if step.files.is_empty() { String::new() } else { format!("\nFiles you must change: {}\n", step.files.join(", ")) },
            if step.check.trim().is_empty() { String::new() } else { format!("\nYou are done when `{}` exits 0. Run it with bash before finishing.\n", step.check.trim()) },
        ),
        tools: None,
        depth: 1,
        parent: Some(parent),
        primary: false,
    };
    (ctx.emit)(Event::StepStatus { step_id: step.id.clone(), status: "running".into(), agent_id: Some(id.clone()) });
    let task = spec.task.clone();
    let before = snapshot(&ctx, &step.files);
    let r = agent::run_agent(ctx.clone(), spec, vec![Message::user(task)]).await;
    let r = match r {
        Ok(o) => gate(&ctx, &id, &step, &before).await.map(|c| format!("{}{c}", o.text)),
        Err(e) => Err(e),
    };
    (ctx.emit)(Event::StepStatus { step_id: step.id.clone(), status: if r.is_ok() { "done" } else { "failed" }.into(), agent_id: None });
    r
}

const PERSONAS: &[(&str, &str)] = &[
    ("Pragmatist", "You favor the simplest solution that works and ships today."),
    ("Skeptic", "You hunt for flaws, edge cases, security and correctness risks before answering."),
    ("Innovator", "You look for a better, more elegant or novel approach than the obvious one."),
];

pub async fn council(ctx: Arc<Ctx>, prompt: String, history: Vec<Message>) -> Result<String> {
    start_root(&ctx, "Council", "mixture of models", &prompt);
    let root = root_spec(&ctx, "Council", "mixture of models");

    let mut members: Vec<(String, String, String)> = vec![]; // (name, model, persona)
    let mut models: Vec<String> = ctx.config.council_models.iter().filter(|m| !m.is_empty()).cloned().collect();
    if models.is_empty() {
        for r in ["main", "coder", "reasoner"] {
            let m = ctx.config.model_for(r);
            if !m.is_empty() && !models.contains(&m) {
                models.push(m);
            }
        }
    }
    if models.len() >= 2 {
        for (i, m) in models.iter().enumerate() {
            let (pn, pd) = PERSONAS[i % PERSONAS.len()];
            members.push((format!("{pn} · {m}"), m.clone(), pd.into()));
        }
    } else {
        // One model: diversity through personas instead.
        let m = models.first().cloned().unwrap_or_default();
        for (pn, pd) in PERSONAS {
            members.push((pn.to_string(), m.clone(), pd.to_string()));
        }
    }

    phase(&ctx, "deliberate", &format!("{} councilors answering independently", members.len()));
    let digest = history_digest(&history);
    let mk = |(i, (name, model, persona)): (usize, &(String, String, String))| {
        let ctx = ctx.clone();
        let spec = AgentSpec {
            id: format!("{}-c{i}", root.id),
            name: name.clone(),
            role: "council member".into(),
            model: model.clone(),
            system_extra: format!("{persona} Investigate with read-only tools if useful, then give your best complete answer."),
            task: prompt.clone(),
            tools: Some(tools::READ_ONLY.iter().map(|s| s.to_string()).collect()),
            depth: 1,
            parent: Some(root.id.clone()),
            primary: false,
        };
        let msg = if digest.is_empty() { prompt.clone() } else { format!("Conversation so far:\n{digest}\n\nQuestion:\n{prompt}") };
        async move { agent::run_agent(ctx, spec, vec![Message::user(msg)]).await.map(|o| o.text) }
    };
    let mut answers = vec![];
    let indexed: Vec<_> = members.iter().enumerate().collect();
    for batch in indexed.chunks(ctx.config.max_parallel.max(1)) {
        let res = join_all(batch.iter().map(|x| mk(*x))).await;
        for ((_, m), r) in batch.iter().zip(res) {
            match r {
                Ok(t) => answers.push((m.0.clone(), t)),
                Err(e) if e.to_string() == "cancelled" => anyhow::bail!("cancelled"),
                Err(e) => answers.push((m.0.clone(), format!("(failed: {e})"))),
            }
        }
    }

    phase(&ctx, "judge", "Judge is fusing the answers");
    let judge = AgentSpec {
        id: format!("{}-judge", root.id),
        name: "Judge".into(),
        role: "synthesizes the council".into(),
        model: ctx.config.model_for("judge"),
        system_extra: String::new(),
        task: prompt.clone(),
        tools: Some(vec![]),
        depth: 1,
        parent: Some(root.id.clone()),
        primary: true,
    };
    let joined: String = answers.iter().map(|(n, a)| format!("### {n}\n{}", clip(a, 5000))).collect::<Vec<_>>().join("\n\n");
    let out = agent::complete(
        &ctx,
        &judge,
        vec![
            Message::system("You are the judge of a council of AI models. Compare their answers, keep what is correct, resolve disagreements with reasoning, and write ONE best final answer for the user in their language (Markdown). Briefly note where councilors disagreed if it matters."),
            Message::user(format!("Question:\n{prompt}\n\nCouncil answers:\n{joined}")),
        ],
    )
    .await;
    (ctx.emit)(Event::AgentEnd { agent_id: root.id.clone(), ok: out.is_ok(), summary: String::new() });
    out
}
