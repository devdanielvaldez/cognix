use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub fn home() -> PathBuf {
    let dir = dirs::home_dir().unwrap_or_else(|| PathBuf::from(".")).join(".cognix");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Which local model plays which part. Every role falls back to `main`.
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Roles {
    pub main: String,
    pub planner: String,
    pub coder: String,
    pub reasoner: String,
    pub fast: String,
    pub judge: String,
    pub embed: String,
    pub vision: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub ollama_url: String,
    /// "ollama" | "llamacpp": where chat runs. llamacpp = a local llama.cpp server on the GPU
    /// (Vulkan), started by Cognix with the models Ollama downloaded. Both stay on this machine.
    pub engine: String,
    /// llama-server binary; empty = look in the usual places.
    pub llamacpp_path: String,
    pub llamacpp_port: u16,
    pub roles: Roles,
    /// "ask" | "auto" | "plan"
    pub permission_mode: String,
    pub max_steps: usize,
    pub max_parallel: usize,
    pub max_depth: usize,
    pub num_ctx: u32,
    pub temperature: f32,
    pub show_thinking: bool,
    pub verify: bool,
    pub council_models: Vec<String>,
    pub rag_auto: Vec<String>,
    pub workspace: Option<String>,
    pub keep_alive: String,
    /// Let agents escalate hard tasks to the Claude Code CLI (cloud; opt-in).
    pub claude_code: bool,
    pub claude_path: String,
    pub claude_model: String,
    pub claude_budget_usd: f32,
    pub claude_timeout_secs: u64,
    /// "off" | "auto" | "always": which turns Claude Code plans for the local agents to build.
    /// "auto" picks heavy turns only (see `routes_to_claude`). Needs `claude_code`.
    pub claude_route: String,
    /// Run enabled git flows automatically in the workspace.
    pub git_autopilot: bool,
    /// Closing the window keeps Cognix running in the menu bar / system tray.
    pub background: bool,
    /// low | medium | high | xhigh | max: how hard agents think and how far they go.
    pub effort: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            ollama_url: "http://127.0.0.1:11434".into(),
            engine: "ollama".into(),
            llamacpp_path: String::new(),
            llamacpp_port: 8089,
            roles: Roles::default(),
            permission_mode: "ask".into(),
            max_steps: 40,
            max_parallel: 1,
            max_depth: 2,
            num_ctx: 8192,
            temperature: 0.4,
            show_thinking: true,
            verify: true,
            council_models: vec![],
            rag_auto: vec![],
            workspace: None,
            keep_alive: "15m".into(),
            claude_code: false,
            claude_path: "claude".into(),
            claude_model: String::new(),
            claude_budget_usd: 0.0,
            claude_timeout_secs: 1800,
            claude_route: "auto".into(),
            git_autopilot: false,
            background: true,
            effort: "medium".into(),
        }
    }
}

impl Config {
    fn effort_rank(&self) -> u8 {
        match self.effort.as_str() {
            "low" => 0,
            "high" => 2,
            "xhigh" => 3,
            "max" => 4,
            _ => 1,
        }
    }

    /// Tool iterations per agent, scaled by effort.
    pub fn steps(&self) -> usize {
        let f = [0.5, 1.0, 1.5, 2.0, 2.5][self.effort_rank() as usize];
        ((self.max_steps as f32 * f).round() as usize).max(5)
    }

    /// Reviewer/fixer rounds in Swarm.
    pub fn verify_rounds(&self) -> usize {
        if !self.verify {
            return 0;
        }
        [0, 2, 2, 3, 3][self.effort_rank() as usize]
    }

    /// The `think` value for a chat request. Thinking models reason by default, so turning it off
    /// has to be explicit; gpt-oss takes a level instead of a boolean. Reasoning only runs at High
    /// effort and above: on CPU it costs minutes per answer.
    pub fn think(&self, model: &str, caps: &[String]) -> Option<serde_json::Value> {
        if !caps.iter().any(|c| c == "thinking") {
            return None;
        }
        // Thinking-only models reason regardless; `false` would only leak the reasoning into the answer.
        if caps.iter().any(|c| c == "always_thinks") {
            return Some(serde_json::json!(true));
        }
        let rank = self.effort_rank();
        if !self.show_thinking || rank <= 1 {
            return Some(serde_json::json!(false));
        }
        if model.contains("gpt-oss") {
            return Some(serde_json::json!(if rank == 2 { "medium" } else { "high" }));
        }
        Some(serde_json::json!(true))
    }

    /// Whether Claude Code should plan this turn (the local agents still do the work). Small local
    /// models plan big changes poorly and slowly, so heavy turns (Swarm, high effort, long or
    /// implementation-style requests) get a cloud plan. Turns with images stay local: they need the vision model.
    pub fn routes_to_claude(&self, mode: &str, text: &str, has_images: bool) -> bool {
        if !self.claude_code || has_images || mode == "council" {
            return false;
        }
        match self.claude_route.as_str() {
            "always" => true,
            "auto" => mode == "swarm" || self.effort_rank() >= 2 || heavy_request(text),
            _ => false,
        }
    }

    /// A line for the system prompt describing how thorough to be.
    pub fn effort_hint(&self) -> &'static str {
        match self.effort_rank() {
            0 => "- Effort: LOW. Be fast and direct: minimal exploration, act on the most likely solution, keep answers short.\n",
            1 => "",
            2 => "- Effort: HIGH. Be thorough: explore the relevant code before changing it, consider edge cases, and verify with builds or tests before finishing.\n",
            _ => "- Effort: MAXIMUM. Be exhaustive: investigate root causes, read all related code, weigh alternatives, test every change and double-check your final answer.\n",
        }
    }

    fn path() -> PathBuf {
        home().join("config.json")
    }

    pub fn load() -> Self {
        std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> anyhow::Result<()> {
        std::fs::write(Self::path(), serde_json::to_string_pretty(self)?)?;
        Ok(())
    }

    pub fn model_for(&self, role: &str) -> String {
        let r = &self.roles;
        let m = match role {
            "planner" => &r.planner,
            "coder" => &r.coder,
            "reasoner" => &r.reasoner,
            "fast" => &r.fast,
            "judge" => &r.judge,
            "embed" => &r.embed,
            "vision" => &r.vision,
            _ => &r.main,
        };
        if m.is_empty() {
            if role == "judge" || role == "planner" {
                return self.model_for("reasoner");
            }
            r.main.clone()
        } else {
            m.clone()
        }
    }
}

/// Pick sensible roles from the installed models (name, size in bytes).
pub fn auto_assign(models: &[(String, u64)]) -> Roles {
    let is_embed = |n: &str| n.contains("embed") || n.contains("bge") || n.contains("minilm");
    let chat: Vec<&(String, u64)> = models.iter().filter(|(n, _)| !is_embed(n)).collect();
    let pick = |prefs: &[&str]| -> String {
        for p in prefs {
            // Prefer the largest variant of the preferred family.
            if let Some((n, _)) = chat
                .iter()
                .filter(|(n, _)| n.contains(p))
                .max_by_key(|(_, s)| *s)
            {
                return n.clone();
            }
        }
        String::new()
    };
    let largest = chat.iter().max_by_key(|(_, s)| *s).map(|(n, _)| n.clone()).unwrap_or_default();
    let smallest = chat.iter().min_by_key(|(_, s)| *s).map(|(n, _)| n.clone()).unwrap_or_default();
    let or = |a: String, b: &String| if a.is_empty() { b.clone() } else { a };

    let main = or(
        pick(&["qwen3-coder", "gpt-oss", "devstral", "qwen3", "mistral-small", "llama3.1", "qwen2.5"]),
        &largest,
    );
    let coder = or(pick(&["qwen3-coder", "devstral", "qwen2.5-coder", "deepseek-coder", "codestral", "coder"]), &main);
    let reasoner = or(pick(&["gpt-oss", "deepseek-r1", "qwen3:", "phi4-reasoning", "magistral", "qwq"]), &main);
    let vision = pick(&["qwen2.5vl", "qwen3-vl", "llama3.2-vision", "gemma3", "mistral-small3", "llava"]);
    let embed = models
        .iter()
        .filter(|(n, _)| is_embed(n))
        .map(|(n, _)| n.clone())
        .find(|n| n.contains("qwen3-embedding") || n.contains("bge-m3"))
        .or_else(|| models.iter().find(|(n, _)| is_embed(n)).map(|(n, _)| n.clone()))
        .unwrap_or_default();

    Roles {
        planner: reasoner.clone(),
        judge: reasoner.clone(),
        fast: smallest,
        main,
        coder,
        reasoner,
        embed,
        vision,
    }
}

/// Heuristic for requests that need real engineering work rather than a quick answer.
fn heavy_request(text: &str) -> bool {
    const KEYWORDS: &[&str] = &[
        "implement", "refactor", "migra", "architect", "arquitect", "debug", "depura", "rewrite", "reescrib",
        "build a", "build an", "crea una app", "crea un sistema", "new feature", "nueva funcionalidad",
        "integra", "optimiz", "test suite", "pruebas para", "stack trace", "traceback", "panicked", "failed to",
        "no compila", "doesn't compile", "does not compile", "arregla el bug", "fix the bug", "corrige el bug",
    ];
    let t = text.to_lowercase();
    t.chars().count() > 600 || t.matches('\n').count() > 12 || KEYWORDS.iter().any(|k| t.contains(k))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(route: &str) -> Config {
        Config { claude_code: true, claude_route: route.into(), ..Config::default() }
    }

    #[test]
    fn routes_heavy_turns_to_claude() {
        let c = cfg("auto");
        assert!(c.routes_to_claude("agent", "Implementa autenticación con JWT en el backend", false));
        assert!(c.routes_to_claude("swarm", "hola", false));
        assert!(c.routes_to_claude("agent", &"x".repeat(700), false));
        assert!(!c.routes_to_claude("agent", "¿qué hace el archivo config.rs?", false));
        assert!(!c.routes_to_claude("agent", "implementa esto", true), "images need the local vision model");
        assert!(!c.routes_to_claude("council", "implementa esto", false));
        assert!(Config { effort: "high".into(), ..cfg("auto") }.routes_to_claude("agent", "hola", false));
        assert!(cfg("always").routes_to_claude("agent", "hola", false));
        assert!(!cfg("off").routes_to_claude("swarm", "implementa esto", false));
        assert!(!Config { claude_code: false, ..cfg("always") }.routes_to_claude("agent", "hola", false));
    }
}
