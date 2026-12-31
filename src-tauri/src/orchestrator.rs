//! Multi-model strategies on top of the single-agent loop:
//! - Swarm: an Architect model designs a DAG of specialized agents, they run
//!   (in parallel where dependencies allow), a Reviewer verifies, fixers repair,
//!   and a Synthesizer writes the final answer. With `claude_plan`, Claude Code is the
//!   Architect and takes over steps the local agents fail twice; everything else stays local.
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
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Plan {
    #[serde(default)]
    pub analysis: String,
    pub steps: Vec<Step>,
}

fn plan_schema() -> Value {
    let s = json!({ "type": "string" });
    json!({
        "type": "object",
        "properties": {
            "analysis": s,
            "steps": { "type": "array", "items": { "type": "object", "properties": {
                "id": s, "title": s, "agent_name": s, "role": s,
                "model_role": { "type": "string", "enum": ["coder", "reasoner", "fast", "main"] },
                "instructions": s, "task": s,
                "depends_on": { "type": "array", "items": s }
            }, "required": ["id", "title", "agent_name", "role", "model_role", "instructions", "task", "depends_on"] } }
        },
        "required": ["analysis", "steps"]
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

pub async fn swarm(ctx: Arc<Ctx>, goal: String, history: Vec<Message>, claude_plan: bool) -> Result<String> {
    let role = if claude_plan { "Claude Code plans, local agents build" } else { "orchestrator" };
    start_root(&ctx, "Swarm", role, &goal);
    let root = root_spec(&ctx, "Swarm", role);
    let out = swarm_inner(&ctx, &root, &goal, &history, claude_plan).await;
    (ctx.emit)(Event::AgentEnd {
        agent_id: root.id.clone(),
        ok: out.is_ok(),
        summary: out.as_ref().map(|s| clip(s, 300)).unwrap_or_else(|e| e.to_string()),
    });
    out
}

async fn swarm_inner(ctx: &Arc<Ctx>, root: &AgentSpec, goal: &str, history: &[Message], claude_plan: bool) -> Result<String> {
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
         Simple goals need ONE step. Prefer fewer, larger steps. Write tasks in the user's language.\n\n\
         Workspace: {}\nFiles:\n{}\n\nRelevant skills agents can load with use_skill:\n{}\n\n{}",
        ctx.workspace.display(),
        workspace_overview(ctx),
        if skills_hint.is_empty() { "(none)".into() } else { skills_hint.join("\n") },
        agent::project_memory(&ctx.workspace),
    );
    let user = format!("Recent conversation:\n{}\n\nGoal:\n{}", history_digest(history), goal);
    let messages = [Message::system(sys), Message::user(user)];
    let plan_v = if claude_plan {
        // If Claude Code declines or fails, the local Architect plans instead and the turn goes on.
        match plan_with_claude(ctx, goal, history).await {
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
                }],
            }
        }
    };
    plan.steps.truncate(8);
    if !plan.analysis.is_empty() {
        (ctx.emit)(Event::Token { agent_id: planner_id.clone(), text: plan.analysis.clone() });
    }
    (ctx.emit)(Event::Plan { agent_id: root.id.clone(), plan: serde_json::to_value(&plan)? });
    (ctx.emit)(Event::AgentEnd { agent_id: planner_id, ok: true, summary: format!("{} steps", plan.steps.len()) });

    // 2. Execute the DAG
    phase(ctx, "execute", &format!("Running {} agents", plan.steps.len()));
    let mut results: HashMap<String, String> = HashMap::new();
    let mut pending: Vec<Step> = plan.steps.clone();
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
                run_step_escalating(ctx.clone(), root.id.clone(), goal.to_string(), step.clone(), deps, claude_plan)
            });
            for (step, res) in batch.iter().zip(join_all(futs).await) {
                let text = match res {
                    Ok(t) => t,
                    Err(e) if e.to_string() == "cancelled" => anyhow::bail!("cancelled"),
                    Err(e) => format!("FAILED: {e}"),
                };
                results.insert(step.id.clone(), text);
            }
        }
    }
    let report: String = plan
        .steps
        .iter()
        .map(|s| format!("## {} — {} ({})\n{}", s.id, s.title, s.agent_name, clip(results.get(&s.id).map(String::as_str).unwrap_or(""), 4000)))
        .collect::<Vec<_>>()
        .join("\n\n");

    // 3. Verify & repair
    let mut review_notes = String::new();
    if ctx.config.permission_mode != "plan" {
        for round in 0..ctx.config.verify_rounds() {
            phase(ctx, "verify", &format!("Reviewer checking the work (round {})", round + 1));
            let reviewer = AgentSpec {
                id: format!("{}-review{}", root.id, round),
                name: "Reviewer".into(),
                role: "strict QA engineer who verifies work against the goal".into(),
                model: ctx.config.model_for("judge"),
                system_extra: "Inspect the actual files and run builds/tests with bash where possible. Do not modify files. \
                    End your report with a line `VERDICT: PASS` or `VERDICT: FAIL`, followed by a numbered list of concrete issues to fix."
                    .into(),
                task: format!("Goal:\n{goal}\n\nWhat the agents report they did:\n{report}{review_notes}"),
                tools: Some(tools::READ_ONLY.iter().map(|s| s.to_string()).chain(["bash".to_string()]).collect()),
                depth: 1,
                parent: Some(root.id.clone()),
                primary: false,
            };
            let task = reviewer.task.clone();
            let verdict = agent::run_agent(ctx.clone(), reviewer, vec![Message::user(task)]).await?.text;
            let passed = !verdict.to_uppercase().contains("VERDICT: FAIL");
            review_notes.push_str(&format!("\n\n## Review round {}\n{}", round + 1, clip(&verdict, 3000)));
            if passed {
                break;
            }
            phase(ctx, "repair", "Fixer is addressing review issues");
            let fixer = AgentSpec {
                id: format!("{}-fix{}", root.id, round),
                name: "Fixer".into(),
                role: "senior engineer who resolves review findings".into(),
                model: ctx.config.model_for("coder"),
                system_extra: "Fix every issue listed by the reviewer. Verify your fixes.".into(),
                task: format!("Goal:\n{goal}\n\nReviewer findings to fix:\n{verdict}"),
                tools: None,
                depth: 1,
                parent: Some(root.id.clone()),
                primary: false,
            };
            let task = fixer.task.clone();
            let fixed = agent::run_agent(ctx.clone(), fixer, vec![Message::user(task)]).await?.text;
            review_notes.push_str(&format!("\n\n## Fixes round {}\n{}", round + 1, clip(&fixed, 3000)));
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
            Message::system("You write the final response to the user for a team of agents. Summarize what was done (files changed, results, how to run/verify), give the answer they asked for, and flag open issues honestly. Use the user's language and Markdown. Don't invent work that isn't in the reports."),
            Message::user(format!("User goal:\n{goal}\n\nAgent reports:\n{report}{review_notes}")),
        ],
    )
    .await
}

/// Ask Claude Code (read-only) for the plan. It can read the repo, so the steps name real files and
/// are spelled out for small local models.
async fn plan_with_claude(ctx: &Arc<Ctx>, goal: &str, history: &[Message]) -> Result<Value> {
    let prompt = format!(
        "You are the Architect for a team of SMALL local models (4-8B parameters, running on CPU) that will do the actual \
         coding in this repository. Inspect the code as needed, but do not edit anything. Each step is executed by a separate \
         local agent that cannot see this conversation or the other steps and has limited reasoning, so every task must be \
         precise and self-contained: exact file paths, the functions or sections to change, what the change is (include short \
         code snippets for anything non-obvious) and a command that verifies it. Prefer 1-6 steps that touch one or two files \
         each. Use depends_on to order steps. model_role: coder = writes/edits code, reasoner = analysis/debugging, \
         fast = quick lookups, main = general. Write tasks in the user's language.\n\n\
         Your final message must be ONLY a JSON object, without prose or code fences, matching this JSON Schema:\n{}\n\n\
         Recent conversation:\n{}\n\nGoal:\n{}",
        plan_schema(),
        history_digest(history),
        goal
    );
    let (emit, turn_id) = (ctx.emit.clone(), ctx.turn_id.clone());
    let progress = move |detail: String| emit(Event::Phase { turn_id: turn_id.clone(), phase: "claude".into(), detail: format!("Claude Code · {detail}") });
    let out = crate::claude::run(&ctx.config, &ctx.workspace, &prompt, false, &progress).await?;
    if !out.ok {
        anyhow::bail!("Claude Code could not plan: {}", clip(&out.answer, 300));
    }
    match (out.answer.find('{'), out.answer.rfind('}')) {
        (Some(a), Some(b)) if b > a => Ok(serde_json::from_str(&out.answer[a..=b])?),
        _ => anyhow::bail!("Claude Code did not return a JSON plan"),
    }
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
async fn run_step_escalating(ctx: Arc<Ctx>, parent: String, goal: String, step: Step, deps: String, escalate: bool) -> Result<String> {
    let mut last = match run_step(ctx.clone(), parent.clone(), goal.clone(), step.clone(), deps.clone(), 0, String::new()).await {
        Err(e) if escalate && e.to_string() != "cancelled" => e,
        r => return r,
    };
    phase(&ctx, "retry", &format!("{} failed; retrying locally", step.title));
    let note = format!("\nA previous attempt at this step failed with: {}. Take a different approach.", clip(&last.to_string(), 500));
    last = match run_step(ctx.clone(), parent.clone(), goal.clone(), step.clone(), deps.clone(), 1, note).await {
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
    let id = format!("{}-{}-claude", parent, crate::skills::slug(&step.id));
    let out = claude_agent(&ctx, id, Some(parent), task).await;
    (ctx.emit)(Event::StepStatus { step_id: step.id.clone(), status: if out.ok { "done" } else { "failed" }.into(), agent_id: None });
    if out.ok { Ok(out.content) } else { Err(anyhow::anyhow!(out.content)) }
}

async fn run_step(ctx: Arc<Ctx>, parent: String, goal: String, step: Step, deps: String, attempt: usize, note: String) -> Result<String> {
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
            "Overall goal (for context): {goal}\n\nYour step — {}:\n{}\n{}{note}",
            step.title,
            step.task,
            if deps.is_empty() { String::new() } else { format!("\nResults from earlier steps:\n{deps}") }
        ),
        tools: None,
        depth: 1,
        parent: Some(parent),
        primary: false,
    };
    (ctx.emit)(Event::StepStatus { step_id: step.id.clone(), status: "running".into(), agent_id: Some(id) });
    let task = spec.task.clone();
    let r = agent::run_agent(ctx.clone(), spec, vec![Message::user(task)]).await;
    (ctx.emit)(Event::StepStatus { step_id: step.id.clone(), status: if r.is_ok() { "done" } else { "failed" }.into(), agent_id: None });
    r.map(|o| o.text)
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
