//! GPU engine: a local llama.cpp server (Vulkan backend, e.g. the AMD GPU of an Intel Mac) that
//! Cognix starts, keeps on one model at a time and stops on exit. It serves the GGUF files Ollama
//! already downloaded and listens on 127.0.0.1 only. Chat goes through it; embeddings, pulls and
//! turns with images stay on Ollama.

use crate::ollama::{split_think, ChatRequest, ChatResult, Delta, FunctionCall, Message, Ollama, ToolCall};
use anyhow::{bail, Result};
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

#[derive(Clone, Debug)]
pub struct Settings {
    /// llama-server binary; empty = look in the usual places.
    pub path: String,
    pub port: u16,
    pub num_ctx: u32,
}

struct Running {
    child: tokio::process::Child,
    model: String,
    num_ctx: u32,
    port: u16,
}

fn server() -> &'static Mutex<Option<Running>> {
    static S: OnceLock<Mutex<Option<Running>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(None))
}

fn expand(p: &str) -> PathBuf {
    match p.trim().strip_prefix("~/") {
        Some(rest) => dirs::home_dir().unwrap_or_default().join(rest),
        None => PathBuf::from(p.trim()),
    }
}

/// GUI apps on macOS get a minimal PATH, so look in the usual build and install locations.
pub fn binary(path: &str) -> Option<PathBuf> {
    if !path.trim().is_empty() {
        let p = expand(path);
        return p.is_file().then_some(p);
    }
    ["~/llama.cpp/build-vk/bin/llama-server", "~/llama.cpp/build/bin/llama-server", "/usr/local/bin/llama-server", "/opt/homebrew/bin/llama-server"]
        .iter()
        .map(|p| expand(p))
        .find(|p| p.is_file())
}

/// Homebrew's MoltenVK driver manifest; the Vulkan loader does not always find it on its own.
fn icd() -> Option<PathBuf> {
    ["/usr/local/opt/molten-vk/etc/vulkan/icd.d/MoltenVK_icd.json", "/opt/homebrew/opt/molten-vk/etc/vulkan/icd.d/MoltenVK_icd.json"]
        .iter()
        .map(PathBuf::from)
        .find(|p| p.is_file())
}

fn command(bin: &PathBuf) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(bin);
    if let Some(icd) = icd() {
        cmd.env("VK_ICD_FILENAMES", icd);
    }
    cmd
}

/// The GPU to use: the first Vulkan device that isn't an Intel iGPU. Splitting work with the iGPU
/// makes a discrete GPU several times slower.
pub async fn device(bin: &PathBuf) -> Option<(String, String)> {
    let out = command(bin).arg("--list-devices").output().await.ok()?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let devices: Vec<(String, String)> = text
        .lines()
        .filter_map(|l| l.trim().strip_prefix("Vulkan"))
        .filter_map(|l| l.split_once(": ").map(|(i, name)| (i.to_string(), name.to_string())))
        .collect();
    devices.iter().find(|(_, n)| !n.contains("Intel")).or(devices.first()).cloned()
}

/// What the Settings screen shows: the binary and the GPU it would run on.
pub async fn status(path: &str) -> Value {
    let Some(bin) = binary(path) else { return json!({ "binary": null, "device": null }) };
    let dev = device(&bin).await.map(|(_, name)| name);
    json!({ "binary": bin.display().to_string(), "device": dev })
}

pub async fn is_loaded(model: &str) -> bool {
    server().lock().await.as_ref().is_some_and(|r| r.model == model)
}

/// Stop the server (app exit, or switching back to Ollama).
pub fn shutdown() {
    if let Ok(mut s) = server().try_lock() {
        if let Some(mut r) = s.take() {
            let _ = r.child.start_kill();
        }
    }
}

fn port_free(port: u16) -> bool {
    std::net::TcpListener::bind(("127.0.0.1", port)).is_ok()
}

/// Processes listening on `port`.
async fn listeners(port: u16) -> Vec<u32> {
    let out = tokio::process::Command::new("lsof").args(["-nP", "-t", &format!("-iTCP:{port}"), "-sTCP:LISTEN"]).output().await;
    out.map(|o| String::from_utf8_lossy(&o.stdout).lines().filter_map(|l| l.trim().parse().ok()).collect()).unwrap_or_default()
}

/// A llama-server Cognix started (serving an Ollama blob under an alias) that outlived its app,
/// e.g. after a crash or a dev restart, where `kill_on_drop` never runs.
async fn is_orphan(pid: u32) -> bool {
    let Ok(out) = tokio::process::Command::new("ps").args(["-o", "args=", "-p", &pid.to_string()]).output().await else { return false };
    let args = String::from_utf8_lossy(&out.stdout);
    args.contains("llama-server") && args.contains("--alias") && args.contains(".ollama/models/blobs/")
}

/// The configured port, after stopping a leftover Cognix server on it; if another program holds
/// it, the next free port instead.
async fn free_port(port: u16) -> Result<u16> {
    if port_free(port) {
        return Ok(port);
    }
    for pid in listeners(port).await {
        if is_orphan(pid).await {
            let _ = tokio::process::Command::new("kill").arg(pid.to_string()).status().await;
        }
    }
    for _ in 0..30 {
        if port_free(port) {
            return Ok(port);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    (port.saturating_add(1)..port.saturating_add(50))
        .find(|p| port_free(*p))
        .ok_or_else(|| anyhow::anyhow!("no free port near {port} for llama-server"))
}

fn log_path() -> PathBuf {
    crate::config::home().join("llama-server.log")
}

/// Make sure the server runs `model` with the configured context and return its base URL and how
/// long loading took. Only one model fits in a small GPU, so a different model restarts it.
async fn ensure(s: &Settings, ollama: &Ollama, model: &str) -> Result<(String, Duration)> {
    let mut guard = server().lock().await;
    if let Some(r) = guard.as_mut() {
        if r.model == model && r.num_ctx == s.num_ctx && matches!(r.child.try_wait(), Ok(None)) {
            return Ok((format!("http://127.0.0.1:{}", r.port), Duration::ZERO));
        }
        let _ = r.child.kill().await;
        *guard = None;
    }
    let started = Instant::now();
    let bin = binary(&s.path).ok_or_else(|| anyhow::anyhow!("llama-server not found. Build llama.cpp with Vulkan or set its path in Settings."))?;
    let gguf = ollama.gguf_path(model).await?;
    let http = reqwest::Client::new();
    let port = free_port(s.port).await?;
    let base = format!("http://127.0.0.1:{port}");
    let log = std::fs::File::create(log_path())?;
    let mut cmd = command(&bin);
    if let Some((index, _)) = device(&bin).await {
        cmd.env("GGML_VK_VISIBLE_DEVICES", index);
    }
    // Tuned on a Radeon Pro 560X: flash attention halves generation speed on these GPUs and small
    // micro-batches keep the display responsive. The layer count is left to `--fit`, which keeps
    // 1.5 GB of VRAM free for the display; forcing every layer onto a 4 GB card spills past it and
    // stalls the whole desktop. Low priority and half the cores leave the machine usable.
    let threads = crate::ollama::balanced_threads().to_string();
    cmd.arg("-m").arg(&gguf)
        .args(["--alias", model, "--host", "127.0.0.1", "--port", &port.to_string()])
        .args(["--fit", "on", "-fitt", "1536", "-fa", "off", "-c", &s.num_ctx.to_string()])
        .args(["-t", &threads, "-tb", &threads, "--prio", "-1", "--poll", "0", "-ub", "128", "--parallel", "1", "--jinja"])
        .stdin(std::process::Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .kill_on_drop(true);
    let mut child = cmd.spawn()?;
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            let tail: String = std::fs::read_to_string(log_path()).unwrap_or_default().lines().rev().take(8).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
            bail!("llama-server exited ({status}):\n{tail}");
        }
        if let Ok(r) = http.get(format!("{base}/health")).send().await {
            if r.status().is_success() {
                break;
            }
        }
        if started.elapsed() > Duration::from_secs(180) {
            let _ = child.kill().await;
            bail!("llama-server did not start within 3 minutes (see {})", log_path().display());
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    *guard = Some(Running { child, model: model.to_string(), num_ctx: s.num_ctx, port });
    Ok((base, started.elapsed()))
}

/// Ollama-style messages to the OpenAI-style ones llama-server takes. Ollama links tool results to
/// calls by order, so the ids are made up here and handed out in the same order.
fn to_chat_messages(messages: &[Message]) -> Vec<Value> {
    let mut out = vec![];
    let mut ids: VecDeque<String> = VecDeque::new();
    let mut n = 0;
    for m in messages {
        match m.role.as_str() {
            "assistant" => {
                let mut v = json!({ "role": "assistant", "content": m.content });
                if !m.tool_calls.is_empty() {
                    let calls: Vec<Value> = m.tool_calls.iter().map(|c| {
                        n += 1;
                        let id = format!("call_{n}");
                        ids.push_back(id.clone());
                        let args = match &c.function.arguments {
                            Value::String(s) => s.clone(),
                            other => other.to_string(),
                        };
                        json!({ "id": id, "type": "function", "function": { "name": c.function.name, "arguments": args } })
                    }).collect();
                    v["tool_calls"] = json!(calls);
                }
                out.push(v);
            }
            "tool" => {
                let id = ids.pop_front().unwrap_or_else(|| {
                    n += 1;
                    format!("call_{n}")
                });
                out.push(json!({ "role": "tool", "tool_call_id": id, "content": m.content }));
            }
            role => out.push(json!({ "role": role, "content": m.content })),
        }
    }
    out
}

fn body(req: &ChatRequest<'_>, stream: bool) -> Value {
    let mut b = json!({ "model": req.model, "messages": to_chat_messages(req.messages), "stream": stream, "cache_prompt": true });
    if let Some(t) = req.tools.filter(|t| !t.is_empty()) {
        b["tools"] = json!(t);
    }
    if let Some(t) = req.options.get("temperature") {
        b["temperature"] = t.clone();
    }
    if let Some(n) = req.options.get("num_predict") {
        b["max_tokens"] = n.clone();
    }
    if let Some(t) = &req.think {
        // Levels (gpt-oss) mean "think"; templates that cannot turn reasoning off ignore this.
        b["chat_template_kwargs"] = json!({ "enable_thinking": t.as_bool().unwrap_or(true) });
    }
    if let Some(f) = &req.format {
        b["response_format"] = json!({ "type": "json_schema", "json_schema": { "name": "output", "schema": f } });
    }
    b
}

async fn post(base: &str, body: &Value) -> Result<reqwest::Response> {
    let r = reqwest::Client::new().post(format!("{base}/v1/chat/completions")).json(body).send().await?;
    if r.status().is_success() {
        return Ok(r);
    }
    let status = r.status();
    let text = r.text().await.unwrap_or_default();
    let msg = serde_json::from_str::<Value>(&text).ok().and_then(|v| v["error"]["message"].as_str().map(String::from)).unwrap_or(text);
    bail!("llama-server {status}: {msg}")
}

fn tool_calls(calls: Vec<(String, String)>) -> Vec<ToolCall> {
    calls
        .into_iter()
        .filter(|(name, _)| !name.is_empty())
        .map(|(name, args)| ToolCall {
            function: FunctionCall { name, arguments: serde_json::from_str(&args).unwrap_or(Value::String(args)) },
        })
        .collect()
}

fn timings(out: &mut ChatResult, t: &Value) {
    out.prompt_tokens = t["prompt_n"].as_u64().unwrap_or(0);
    out.output_tokens = t["predicted_n"].as_u64().unwrap_or(0);
    out.prompt_eval_ns = (t["prompt_ms"].as_f64().unwrap_or(0.0) * 1e6) as u64;
    out.eval_ns = (t["predicted_ms"].as_f64().unwrap_or(0.0) * 1e6) as u64;
}

pub async fn chat_stream(s: &Settings, ollama: &Ollama, req: ChatRequest<'_>, cancel: &AtomicBool, mut on: impl FnMut(Delta)) -> Result<ChatResult> {
    let (base, load) = ensure(s, ollama, req.model).await?;
    let resp = post(&base, &body(&req, true)).await?;
    let mut out = ChatResult { message: Message::assistant(""), load_ns: load.as_nanos() as u64, ..Default::default() };
    let mut thinking = String::new();
    let mut calls: Vec<(String, String)> = vec![];
    let mut stream = resp.bytes_stream();
    let mut buf: Vec<u8> = Vec::new();
    while let Some(chunk) = stream.next().await {
        if cancel.load(Ordering::Relaxed) {
            bail!("cancelled");
        }
        buf.extend_from_slice(&chunk?);
        while let Some(pos) = buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = buf.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line);
            let Some(data) = line.trim().strip_prefix("data:").map(str::trim) else { continue };
            if data == "[DONE]" {
                continue;
            }
            let v: Value = serde_json::from_str(data)?;
            if let Some(e) = v["error"]["message"].as_str() {
                bail!("llama-server: {e}");
            }
            let choice = &v["choices"][0];
            let d = &choice["delta"];
            if let Some(t) = d["reasoning_content"].as_str().filter(|t| !t.is_empty()) {
                thinking.push_str(t);
                on(Delta::Thinking(t));
            }
            if let Some(c) = d["content"].as_str().filter(|c| !c.is_empty()) {
                out.message.content.push_str(c);
                on(Delta::Content(c));
            }
            for tc in d["tool_calls"].as_array().into_iter().flatten() {
                let i = tc["index"].as_u64().unwrap_or(calls.len() as u64) as usize;
                if calls.len() <= i {
                    calls.resize(i + 1, Default::default());
                }
                calls[i].0.push_str(tc["function"]["name"].as_str().unwrap_or(""));
                calls[i].1.push_str(tc["function"]["arguments"].as_str().unwrap_or(""));
            }
            if let Some(r) = choice["finish_reason"].as_str() {
                out.done_reason = if r == "length" { "length".into() } else { "stop".into() };
            }
            if v["timings"].is_object() {
                timings(&mut out, &v["timings"]);
            }
        }
    }
    out.message.tool_calls = tool_calls(calls);
    if thinking.is_empty() {
        if let Some((t, c)) = split_think(&out.message.content) {
            (thinking, out.message.content) = (t, c);
        }
    }
    if !thinking.is_empty() {
        out.message.thinking = Some(thinking);
    }
    Ok(out)
}

/// Non-streaming structured call constrained by a JSON schema.
pub async fn chat_json(s: &Settings, ollama: &Ollama, req: ChatRequest<'_>) -> Result<String> {
    let (base, _) = ensure(s, ollama, req.model).await?;
    let v: Value = post(&base, &body(&req, false)).await?.json().await?;
    Ok(v["choices"][0]["message"]["content"].as_str().unwrap_or("").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_tool_results_to_calls_in_order() {
        let mut a = Message::assistant("");
        a.tool_calls = vec![
            ToolCall { function: FunctionCall { name: "read_file".into(), arguments: json!({ "path": "a.rs" }) } },
            ToolCall { function: FunctionCall { name: "grep".into(), arguments: json!({ "pattern": "x" }) } },
        ];
        let msgs = to_chat_messages(&[Message::user("hi"), a, Message::tool("read_file", "A"), Message::tool("grep", "B")]);
        assert_eq!(msgs[1]["tool_calls"][0]["id"], "call_1");
        assert_eq!(msgs[1]["tool_calls"][0]["function"]["arguments"], r#"{"path":"a.rs"}"#);
        assert_eq!(msgs[2]["tool_call_id"], "call_1");
        assert_eq!(msgs[3]["tool_call_id"], "call_2");
    }

    #[test]
    fn parses_streamed_tool_call_arguments() {
        let calls = tool_calls(vec![("read_file".into(), r#"{"path": "src/main.rs"}"#.into()), (String::new(), String::new())]);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].function.arguments["path"], "src/main.rs");
    }
}
