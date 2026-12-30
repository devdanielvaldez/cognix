//! Curated Ollama models and role combos, matched against the user's hardware.

use serde::Serialize;
use serde_json::{json, Value};

#[derive(Serialize, Clone)]
pub struct Entry {
    pub name: &'static str,
    pub label: &'static str,
    pub roles: &'static [&'static str],
    pub size_gb: f32,
    pub min_ram_gb: u32,
    pub tools: bool,
    pub thinking: bool,
    pub vision: bool,
    pub note: &'static str,
}

const fn e(
    name: &'static str, label: &'static str, roles: &'static [&'static str], size_gb: f32, min_ram_gb: u32,
    tools: bool, thinking: bool, vision: bool, note: &'static str,
) -> Entry {
    Entry { name, label, roles, size_gb, min_ram_gb, tools, thinking, vision, note }
}

pub const CATALOG: &[Entry] = &[
    // Coding agents
    e("qwen3-coder:30b", "Qwen3 Coder 30B (MoE)", &["main", "coder"], 19.0, 24, true, false, false, "Best local agentic coder. MoE with ~3B active parameters: fast for its size."),
    e("devstral:24b", "Devstral 24B", &["coder", "main"], 14.0, 20, true, false, false, "Mistral's model trained for software-engineering agents (multi-file edits, tools)."),
    e("qwen2.5-coder:14b", "Qwen2.5 Coder 14B", &["coder"], 9.0, 16, true, false, false, "Solid code generation and repair at a mid size."),
    e("qwen2.5-coder:7b", "Qwen2.5 Coder 7B", &["coder"], 4.7, 8, true, false, false, "The best coder that fits comfortably in 8–16 GB."),
    // Reasoning / general agents
    e("gpt-oss:20b", "GPT-OSS 20B", &["reasoner", "planner", "judge", "main"], 14.0, 16, true, true, false, "OpenAI's open-weight reasoning model with native tools. Great architect and judge."),
    e("gpt-oss:120b", "GPT-OSS 120B", &["reasoner", "planner", "judge", "main"], 65.0, 80, true, true, false, "Top-tier open model for large workstations."),
    e("qwen3:30b", "Qwen3 30B (MoE)", &["main", "reasoner"], 19.0, 24, true, true, false, "Fast MoE generalist with hybrid reasoning."),
    e("qwen3:14b", "Qwen3 14B", &["main", "reasoner", "planner"], 9.3, 16, true, true, false, "Excellent all-rounder with reasoning and tools."),
    e("qwen3:8b", "Qwen3 8B", &["main", "reasoner", "planner"], 5.2, 10, true, true, false, "The best general agent for 16 GB machines."),
    e("qwen3:4b", "Qwen3 4B", &["fast"], 2.5, 6, true, true, false, "Small but capable: routing, summaries and quick lookups."),
    e("deepseek-r1:14b", "DeepSeek-R1 14B", &["reasoner", "judge"], 9.0, 16, true, true, false, "Deep chain-of-thought for debugging and math."),
    e("deepseek-r1:8b", "DeepSeek-R1 8B", &["reasoner", "judge"], 5.2, 10, true, true, false, "Distilled reasoning in 8B."),
    e("llama3.1:8b", "Llama 3.1 8B", &["main", "fast"], 4.9, 10, true, false, false, "Reliable generalist with tools."),
    e("llama3.2:3b", "Llama 3.2 3B", &["fast"], 2.0, 4, true, false, false, "Very fast helper model."),
    e("phi4-mini:3.8b", "Phi-4 Mini", &["fast"], 2.5, 6, true, false, false, "Small and a strong reasoner for its size."),
    // Vision
    e("mistral-small3.2:24b", "Mistral Small 3.2 24B", &["main", "vision"], 15.0, 20, true, false, true, "Tools and vision in a single model."),
    e("qwen2.5vl:7b", "Qwen2.5-VL 7B", &["vision"], 6.0, 10, true, false, true, "Screenshots, UI mockups and documents."),
    e("gemma3:12b", "Gemma 3 12B", &["vision"], 8.1, 14, false, false, true, "Good multilingual vision model (no native tools)."),
    e("gemma3:4b", "Gemma 3 4B", &["vision"], 3.3, 6, false, false, true, "Lightweight vision model."),
    // Embeddings
    e("qwen3-embedding:0.6b", "Qwen3 Embedding 0.6B", &["embed"], 0.6, 2, false, false, false, "Best multilingual retrieval quality per GB. Recommended for RAG."),
    e("bge-m3", "BGE-M3", &["embed"], 1.2, 2, false, false, false, "Multilingual, long inputs."),
    e("nomic-embed-text", "Nomic Embed Text", &["embed"], 0.27, 1, false, false, false, "Tiny and fast, English-focused."),
    e("embeddinggemma", "EmbeddingGemma 300M", &["embed"], 0.6, 2, false, false, false, "Google's small multilingual embedder."),
];

pub fn hardware() -> Value {
    let mut sys = sysinfo::System::new();
    sys.refresh_memory();
    sys.refresh_cpu_all();
    let ram_gb = (sys.total_memory() as f64 / 1_073_741_824.0).round();
    let arch = std::env::consts::ARCH;
    let os = std::env::consts::OS;
    let accel = match (os, arch) {
        ("macos", "aarch64") => "Apple Silicon · Metal (unified memory)",
        ("macos", _) => "Intel Mac · CPU inference (no GPU)",
        _ => "CUDA / ROCm if available, otherwise CPU",
    };
    let cpu = sys.cpus().first().map(|c| c.brand().to_string()).unwrap_or_default();
    json!({ "ram_gb": ram_gb, "arch": arch, "os": os, "accel": accel, "cpu": cpu, "cores": sys.cpus().len() })
}

/// Model team presets by memory tier. Models are loaded one at a time (keep_alive swaps them),
/// so each model must fit on its own, not the sum.
pub fn combos(ram_gb: f64) -> Value {
    let all = json!([
        { "id": "lite", "name": "Lite · 8 GB", "min_ram": 8, "description": "Small and nimble. Good for targeted edits and RAG chat.",
          "roles": { "main": "qwen3:4b", "coder": "qwen2.5-coder:7b", "reasoner": "qwen3:4b", "fast": "llama3.2:3b", "embed": "qwen3-embedding:0.6b" } },
        { "id": "balanced", "name": "Balanced · 16 GB", "min_ram": 14, "description": "The best team for 16 GB: Qwen3 8B as the agent, Qwen Coder for code, R1 for hard reasoning.",
          "roles": { "main": "qwen3:8b", "coder": "qwen2.5-coder:7b", "reasoner": "deepseek-r1:8b", "planner": "qwen3:8b", "judge": "qwen3:8b", "fast": "qwen3:4b", "embed": "qwen3-embedding:0.6b", "vision": "qwen2.5vl:7b" } },
        { "id": "pro", "name": "Pro · 32 GB", "min_ram": 28, "description": "Qwen3-Coder MoE as the agent, GPT-OSS as architect and judge.",
          "roles": { "main": "qwen3-coder:30b", "coder": "qwen3-coder:30b", "reasoner": "gpt-oss:20b", "planner": "gpt-oss:20b", "judge": "gpt-oss:20b", "fast": "qwen3:4b", "embed": "qwen3-embedding:0.6b", "vision": "qwen2.5vl:7b" } },
        { "id": "beast", "name": "Workstation · 96 GB+", "min_ram": 90, "description": "GPT-OSS 120B plans and judges; Qwen3-Coder and Devstral build.",
          "roles": { "main": "qwen3-coder:30b", "coder": "devstral:24b", "reasoner": "gpt-oss:120b", "planner": "gpt-oss:120b", "judge": "gpt-oss:120b", "fast": "qwen3:4b", "embed": "qwen3-embedding:0.6b", "vision": "mistral-small3.2:24b" } }
    ]);
    let best = all
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["min_ram"].as_f64().unwrap_or(0.0) <= ram_gb)
        .last()
        .map(|c| c["id"].clone())
        .unwrap_or(json!("lite"));
    json!({ "combos": all, "recommended": best })
}
