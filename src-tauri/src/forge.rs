//! Forge: teach local models your data.
//! - Datasets: synthesize Q&A from a knowledge collection, import JSONL, or save chat examples.
//! - Bake: instant specialization through an Ollama Modelfile (SYSTEM + few-shot MESSAGEs).
//! - LoRA: real fine-tuning with MLX (Apple Silicon) or Unsloth (NVIDIA), then import into Ollama.
//! - Export: a ready-to-run training bundle for a GPU machine or Colab.

use crate::config::home;
use crate::events::{Emitter, Event};
use crate::ollama::{Message, Ollama};
use crate::rag::RagStore;
use crate::skills::slug;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use tokio::io::{AsyncBufReadExt, BufReader};

fn root() -> PathBuf {
    let d = home().join("forge");
    let _ = std::fs::create_dir_all(d.join("datasets"));
    let _ = std::fs::create_dir_all(d.join("runs"));
    d
}

fn ds_dir(name: &str) -> PathBuf {
    root().join("datasets").join(slug(name))
}

#[derive(Serialize)]
pub struct Backends {
    pub arch: String,
    pub os: String,
    pub python: Option<String>,
    pub mlx: bool,
    pub unsloth: bool,
    pub cuda: bool,
    pub recommended: String,
    pub note: String,
}

async fn py_ok(py: &str, code: &str) -> bool {
    tokio::process::Command::new(py)
        .args(["-c", code])
        .output()
        .await
        .map(|o| o.status.success())
        .unwrap_or(false)
}

async fn python() -> Option<String> {
    for p in ["python3", "python"] {
        if py_ok(p, "import sys; assert sys.version_info >= (3, 9)").await {
            return Some(p.into());
        }
    }
    None
}

pub async fn detect() -> Backends {
    let arch = std::env::consts::ARCH.to_string();
    let os = std::env::consts::OS.to_string();
    let py = python().await;
    let (mut mlx, mut unsloth, mut cuda) = (false, false, false);
    if let Some(p) = &py {
        mlx = os == "macos" && arch == "aarch64" && py_ok(p, "import mlx_lm").await;
        unsloth = py_ok(p, "import unsloth").await;
        cuda = py_ok(p, "import torch; assert torch.cuda.is_available()").await;
    }
    let (recommended, note) = if mlx {
        ("mlx", "MLX detected: LoRA fine-tuning runs locally on your Apple GPU.")
    } else if unsloth && cuda {
        ("unsloth", "Unsloth + CUDA detected: LoRA fine-tuning runs locally on your NVIDIA GPU.")
    } else if os == "macos" && arch == "aarch64" {
        ("mlx", "Apple Silicon: install MLX with `pip install mlx-lm` to enable local LoRA training.")
    } else if os == "macos" {
        ("export", "Intel Mac: no GPU training backend. Use Bake (instant) or Export a bundle to train on Colab / a GPU box, then Import the GGUF.")
    } else {
        ("unsloth", "Install Unsloth (`pip install unsloth`) on an NVIDIA GPU, or Export a bundle for Colab.")
    };
    Backends { arch, os, python: py, mlx, unsloth, cuda, recommended: recommended.into(), note: note.into() }
}

#[derive(Serialize, Deserialize)]
pub struct DatasetInfo {
    pub name: String,
    pub examples: usize,
    pub source: String,
    pub created: String,
}

pub fn list_datasets() -> Vec<DatasetInfo> {
    let mut out = vec![];
    for e in std::fs::read_dir(root().join("datasets")).into_iter().flatten().flatten() {
        if let Ok(t) = std::fs::read_to_string(e.path().join("meta.json")) {
            if let Ok(mut m) = serde_json::from_str::<DatasetInfo>(&t) {
                m.examples = read_examples(&m.name).len();
                out.push(m);
            }
        }
    }
    out
}

pub fn read_examples(name: &str) -> Vec<Value> {
    std::fs::read_to_string(ds_dir(name).join("data.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

fn write_dataset(name: &str, source: &str, examples: &[Value], append: bool) -> Result<DatasetInfo> {
    let d = ds_dir(name);
    std::fs::create_dir_all(&d)?;
    let mut all = if append { read_examples(name) } else { vec![] };
    all.extend_from_slice(examples);
    let body: String = all.iter().map(|e| format!("{e}\n")).collect();
    std::fs::write(d.join("data.jsonl"), &body)?;
    // MLX expects train/valid splits in the same folder.
    let n_valid = (all.len() / 10).max(1).min(all.len());
    let (valid, train) = all.split_at(n_valid);
    let train = if train.is_empty() { valid } else { train };
    std::fs::write(d.join("train.jsonl"), train.iter().map(|e| format!("{e}\n")).collect::<String>())?;
    std::fs::write(d.join("valid.jsonl"), valid.iter().map(|e| format!("{e}\n")).collect::<String>())?;
    let info = DatasetInfo { name: name.into(), examples: all.len(), source: source.into(), created: chrono::Local::now().to_rfc3339() };
    std::fs::write(d.join("meta.json"), serde_json::to_string_pretty(&info)?)?;
    Ok(info)
}

fn chat_example(system: &str, q: &str, a: &str) -> Value {
    let mut msgs = vec![];
    if !system.is_empty() {
        msgs.push(json!({ "role": "system", "content": system }));
    }
    msgs.push(json!({ "role": "user", "content": q }));
    msgs.push(json!({ "role": "assistant", "content": a }));
    json!({ "messages": msgs })
}

pub fn add_example(name: &str, system: &str, prompt: &str, response: &str) -> Result<DatasetInfo> {
    write_dataset(name, "chat", &[chat_example(system, prompt, response)], true)
}

pub fn import_jsonl(name: &str, path: &str) -> Result<DatasetInfo> {
    let text = std::fs::read_to_string(path)?;
    let mut ex = vec![];
    for l in text.lines().filter(|l| !l.trim().is_empty()) {
        let v: Value = serde_json::from_str(l).context("each line must be JSON")?;
        // Accept chat format, {prompt, completion}, or {instruction, output}.
        let e = if v.get("messages").is_some() {
            v
        } else if let (Some(p), Some(c)) = (v["prompt"].as_str().or(v["instruction"].as_str()), v["completion"].as_str().or(v["output"].as_str()).or(v["response"].as_str())) {
            chat_example("", p, c)
        } else {
            continue;
        };
        ex.push(e);
    }
    if ex.is_empty() {
        bail!("No usable examples. Expected {{\"messages\": [...]}} or {{\"prompt\", \"completion\"}} lines.");
    }
    write_dataset(name, &format!("import:{path}"), &ex, true)
}

/// Self-instruct: turn knowledge chunks into grounded Q&A pairs with a local model.
pub async fn synthesize(
    ollama: &Ollama,
    rag: &RagStore,
    emit: &Emitter,
    name: &str,
    collection: &str,
    model: &str,
    system: &str,
    max_chunks: usize,
    pairs_per_chunk: usize,
    num_ctx: u32,
) -> Result<DatasetInfo> {
    let job = format!("dataset:{name}");
    let mut chunks = rag.chunks(collection)?;
    if chunks.is_empty() {
        bail!("Collection is empty");
    }
    // Spread the sample across the whole collection.
    let stride = (chunks.len() / max_chunks.max(1)).max(1);
    chunks = chunks.into_iter().step_by(stride).take(max_chunks).collect();
    let schema = json!({ "type": "object", "properties": { "pairs": { "type": "array", "items": {
        "type": "object", "properties": { "question": { "type": "string" }, "answer": { "type": "string" } },
        "required": ["question", "answer"] } } }, "required": ["pairs"] });
    let mut ex = vec![];
    for (i, c) in chunks.iter().enumerate() {
        let msgs = [
            Message::system(format!(
                "You create high-quality fine-tuning data. From the passage, write {pairs_per_chunk} diverse question/answer pairs a user might ask. \
                 Answers must be fully grounded in the passage, self-contained, and detailed. Use the passage's language."
            )),
            Message::user(format!("Source: {}\n\n{}", c.source, c.text)),
        ];
        match ollama.chat_json(model, &msgs, schema.clone(), json!({ "temperature": 0.7, "num_ctx": num_ctx })).await {
            Ok(v) => {
                for p in v["pairs"].as_array().into_iter().flatten() {
                    if let (Some(q), Some(a)) = (p["question"].as_str(), p["answer"].as_str()) {
                        ex.push(chat_example(system, q, a));
                    }
                }
                emit(Event::ForgeLog { job: job.clone(), line: format!("[{}/{}] {} → {} examples", i + 1, chunks.len(), short(&c.source), ex.len()), finished: false, ok: true });
            }
            Err(e) => emit(Event::ForgeLog { job: job.clone(), line: format!("[{}/{}] skipped: {e}", i + 1, chunks.len()), finished: false, ok: true }),
        }
    }
    let info = write_dataset(name, &format!("rag:{collection}"), &ex, true)?;
    emit(Event::ForgeLog { job, line: format!("Dataset '{name}' now has {} examples", info.examples), finished: true, ok: true });
    Ok(info)
}

fn short(p: &str) -> String {
    p.rsplit('/').next().unwrap_or(p).to_string()
}

async fn stream_cmd(emit: &Emitter, job: &str, program: &str, args: &[String], cwd: &Path) -> Result<bool> {
    emit(Event::ForgeLog { job: job.into(), line: format!("$ {program} {}", args.join(" ")), finished: false, ok: true });
    let mut child = tokio::process::Command::new(program)
        .args(args)
        .current_dir(cwd)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .with_context(|| format!("failed to start {program}"))?;
    let out = BufReader::new(child.stdout.take().unwrap());
    let err = BufReader::new(child.stderr.take().unwrap());
    let (e1, e2) = (emit.clone(), emit.clone());
    let (j1, j2) = (job.to_string(), job.to_string());
    let t1 = tokio::spawn(async move {
        let mut l = out.lines();
        while let Ok(Some(line)) = l.next_line().await {
            e1(Event::ForgeLog { job: j1.clone(), line, finished: false, ok: true });
        }
    });
    let t2 = tokio::spawn(async move {
        // Progress bars use \r; split on it so the UI gets live updates.
        let mut l = err.split(b'\r');
        while let Ok(Some(seg)) = l.next_segment().await {
            for line in String::from_utf8_lossy(&seg).lines() {
                if !line.trim().is_empty() {
                    e2(Event::ForgeLog { job: j2.clone(), line: line.to_string(), finished: false, ok: true });
                }
            }
        }
    });
    let status = child.wait().await?;
    let _ = tokio::join!(t1, t2);
    Ok(status.success())
}

async fn base_template(ollama: &Ollama, base: &str) -> Option<String> {
    let v: Value = reqwest::Client::new()
        .post(format!("{}/api/show", ollama.base))
        .json(&json!({ "model": base }))
        .send()
        .await
        .ok()?
        .json()
        .await
        .ok()?;
    v["template"].as_str().filter(|t| !t.is_empty()).map(String::from)
}

fn esc(s: &str) -> String {
    s.replace("\"\"\"", "\\\"\\\"\\\"")
}

#[derive(Deserialize)]
pub struct BakeReq {
    pub name: String,
    pub base: String,
    pub system: String,
    pub dataset: Option<String>,
    pub few_shot: usize,
    pub temperature: f32,
    pub num_ctx: u32,
}

/// Instant specialization: no training, just a Modelfile with persona + examples.
pub async fn bake(emit: &Emitter, r: BakeReq) -> Result<String> {
    let job = format!("bake:{}", r.name);
    let mut mf = format!("FROM {}\nPARAMETER temperature {}\nPARAMETER num_ctx {}\n", r.base, r.temperature, r.num_ctx);
    if !r.system.trim().is_empty() {
        mf.push_str(&format!("SYSTEM \"\"\"{}\"\"\"\n", esc(r.system.trim())));
    }
    if let Some(ds) = r.dataset.as_deref().filter(|d| !d.is_empty()) {
        for e in read_examples(ds).iter().take(r.few_shot) {
            for m in e["messages"].as_array().into_iter().flatten() {
                let role = m["role"].as_str().unwrap_or("");
                if role == "user" || role == "assistant" {
                    mf.push_str(&format!("MESSAGE {role} \"\"\"{}\"\"\"\n", esc(m["content"].as_str().unwrap_or(""))));
                }
            }
        }
    }
    let dir = root().join("runs").join(slug(&r.name));
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("Modelfile"), &mf)?;
    let ok = stream_cmd(emit, &job, "ollama", &["create".into(), r.name.clone(), "-f".into(), "Modelfile".into()], &dir).await?;
    emit(Event::ForgeLog { job, line: if ok { format!("✓ Model '{}' created", r.name) } else { "✗ ollama create failed".into() }, finished: true, ok });
    if !ok {
        bail!("ollama create failed");
    }
    Ok(r.name)
}

#[derive(Deserialize, Clone)]
pub struct TrainReq {
    pub name: String,
    pub dataset: String,
    /// "mlx" | "unsloth"
    pub backend: String,
    /// Hugging Face model id to train.
    pub hf_model: String,
    /// Ollama model whose chat template the result should use.
    pub ollama_base: String,
    pub iters: u32,
    pub learning_rate: f64,
    pub rank: u32,
    pub system: String,
}

fn unsloth_script(r: &TrainReq, data: &Path, out: &Path) -> String {
    format!(
        r#"# Generated by Cognix Forge — LoRA fine-tune with Unsloth (NVIDIA GPU / Colab)
# pip install unsloth
from unsloth import FastLanguageModel
from datasets import load_dataset
from trl import SFTTrainer, SFTConfig

BASE, DATA, OUT = "{base}", r"{data}", r"{out}"
model, tok = FastLanguageModel.from_pretrained(BASE, max_seq_length=4096, load_in_4bit=True)
model = FastLanguageModel.get_peft_model(
    model, r={rank}, lora_alpha={alpha}, lora_dropout=0,
    target_modules=["q_proj", "k_proj", "v_proj", "o_proj", "gate_proj", "up_proj", "down_proj"],
    use_gradient_checkpointing="unsloth",
)
ds = load_dataset("json", data_files=DATA)["train"]
ds = ds.map(lambda e: {{"text": tok.apply_chat_template(e["messages"], tokenize=False)}})
trainer = SFTTrainer(
    model=model, tokenizer=tok, train_dataset=ds,
    args=SFTConfig(dataset_text_field="text", per_device_train_batch_size=2, gradient_accumulation_steps=4,
                   max_steps={iters}, learning_rate={lr}, logging_steps=5, warmup_steps=5,
                   output_dir=OUT + "/checkpoints", report_to="none"),
)
trainer.train()
model.save_pretrained_gguf(OUT + "/gguf", tok, quantization_method="q4_k_m")
print("GGUF saved to", OUT + "/gguf")
"#,
        base = r.hf_model,
        data = data.display(),
        out = out.display(),
        rank = r.rank,
        alpha = r.rank * 2,
        iters = r.iters,
        lr = r.learning_rate,
    )
}

/// Write a self-contained training bundle (dataset + script + README) for another machine.
pub fn export_bundle(r: &TrainReq) -> Result<String> {
    let out = root().join("runs").join(format!("{}-bundle", slug(&r.name)));
    std::fs::create_dir_all(&out)?;
    std::fs::copy(ds_dir(&r.dataset).join("data.jsonl"), out.join("data.jsonl"))?;
    std::fs::write(out.join("train_unsloth.py"), unsloth_script(r, Path::new("data.jsonl"), Path::new(".")))?;
    std::fs::write(
        out.join("README.md"),
        format!(
            "# Cognix Forge bundle: {name}\n\n1. Copy this folder to a machine with an NVIDIA GPU (or upload to Google Colab).\n2. `pip install unsloth`\n3. `python train_unsloth.py`\n4. Bring back the `.gguf` from `gguf/` and use **Forge → Import** in Cognix (base for template: `{base}`).\n",
            name = r.name,
            base = r.ollama_base
        ),
    )?;
    Ok(out.to_string_lossy().into())
}

pub async fn import_model(ollama: &Ollama, emit: &Emitter, name: &str, path: &str, ollama_base: &str, system: &str, job: &str) -> Result<String> {
    let dir = root().join("runs").join(slug(name));
    std::fs::create_dir_all(&dir)?;
    let mut mf = format!("FROM {path}\n");
    if let Some(t) = base_template(ollama, ollama_base).await {
        mf.push_str(&format!("TEMPLATE \"\"\"{}\"\"\"\n", esc(&t)));
    }
    if !system.trim().is_empty() {
        mf.push_str(&format!("SYSTEM \"\"\"{}\"\"\"\n", esc(system.trim())));
    }
    std::fs::write(dir.join("Modelfile"), &mf)?;
    let mut args: Vec<String> = vec!["create".into(), name.into(), "-f".into(), "Modelfile".into()];
    if Path::new(path).is_dir() {
        args.extend(["--quantize".into(), "q4_K_M".into()]);
    }
    let ok = stream_cmd(emit, job, "ollama", &args, &dir).await?;
    emit(Event::ForgeLog { job: job.into(), line: if ok { format!("✓ Model '{name}' is ready in Ollama") } else { "✗ import failed".into() }, finished: true, ok });
    if !ok {
        bail!("ollama create failed");
    }
    Ok(name.into())
}

pub async fn train(ollama: &Ollama, emit: &Emitter, r: TrainReq) -> Result<String> {
    let job = format!("train:{}", r.name);
    let b = detect().await;
    let py = b.python.clone().context("Python 3.9+ not found")?;
    let data = ds_dir(&r.dataset);
    if !data.join("train.jsonl").exists() {
        bail!("Dataset '{}' not found", r.dataset);
    }
    let out = root().join("runs").join(slug(&r.name));
    std::fs::create_dir_all(&out)?;
    let artifact = match r.backend.as_str() {
        "mlx" => {
            if !b.mlx {
                bail!("mlx-lm not available. On Apple Silicon run: pip install mlx-lm");
            }
            let adapters = out.join("adapters");
            let ok = stream_cmd(emit, &job, &py, &[
                "-m".into(), "mlx_lm.lora".into(), "--model".into(), r.hf_model.clone(), "--train".into(),
                "--data".into(), data.to_string_lossy().into(), "--iters".into(), r.iters.to_string(),
                "--learning-rate".into(), r.learning_rate.to_string(), "--batch-size".into(), "2".into(),
                "--num-layers".into(), "16".into(), "--adapter-path".into(), adapters.to_string_lossy().into(),
            ], &out).await?;
            if !ok {
                bail!("MLX training failed (see log)");
            }
            let fused = out.join("fused");
            let ok = stream_cmd(emit, &job, &py, &[
                "-m".into(), "mlx_lm.fuse".into(), "--model".into(), r.hf_model.clone(),
                "--adapter-path".into(), adapters.to_string_lossy().into(),
                "--save-path".into(), fused.to_string_lossy().into(), "--de-quantize".into(),
            ], &out).await?;
            if !ok {
                bail!("MLX fuse failed (see log)");
            }
            fused
        }
        "unsloth" => {
            let script = out.join("train_unsloth.py");
            std::fs::write(&script, unsloth_script(&r, &data.join("data.jsonl"), &out))?;
            if !stream_cmd(emit, &job, &py, &[script.to_string_lossy().into()], &out).await? {
                bail!("Unsloth training failed (see log)");
            }
            std::fs::read_dir(out.join("gguf"))?
                .flatten()
                .map(|e| e.path())
                .find(|p| p.extension().and_then(|e| e.to_str()) == Some("gguf"))
                .context("no .gguf produced")?
        }
        other => bail!("unknown backend {other}"),
    };
    import_model(ollama, emit, &r.name, &artifact.to_string_lossy(), &r.ollama_base, &r.system, &job).await
}
