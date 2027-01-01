use anyhow::{anyhow, bail, Result};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Message {
    pub role: String,
    #[serde(default)]
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<String>,
}

impl Message {
    pub fn new(role: &str, content: impl Into<String>) -> Self {
        Self { role: role.into(), content: content.into(), ..Default::default() }
    }
    pub fn system(c: impl Into<String>) -> Self {
        Self::new("system", c)
    }
    pub fn user(c: impl Into<String>) -> Self {
        Self::new("user", c)
    }
    pub fn assistant(c: impl Into<String>) -> Self {
        Self::new("assistant", c)
    }
    pub fn tool(name: &str, c: impl Into<String>) -> Self {
        Self { tool_name: Some(name.into()), ..Self::new("tool", c) }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolCall {
    pub function: FunctionCall,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FunctionCall {
    pub name: String,
    #[serde(default)]
    pub arguments: Value,
}

pub enum Delta<'a> {
    Content(&'a str),
    Thinking(&'a str),
}

pub struct ChatRequest<'a> {
    pub model: &'a str,
    pub messages: &'a [Message],
    pub tools: Option<&'a [Value]>,
    pub format: Option<Value>,
    /// Sent as-is when set: true/false, or a level ("low"/"medium"/"high") for gpt-oss.
    pub think: Option<Value>,
    pub options: Value,
    pub keep_alive: &'a str,
}

#[derive(Debug, Default)]
pub struct ChatResult {
    pub message: Message,
    pub prompt_tokens: u64,
    pub output_tokens: u64,
    pub eval_ns: u64,
    /// "stop" when the model finished, "length" when it hit num_predict.
    pub done_reason: String,
    pub prompt_eval_ns: u64,
    pub load_ns: u64,
}

impl ChatResult {
    pub fn tokens_per_sec(&self) -> f64 {
        if self.eval_ns == 0 {
            0.0
        } else {
            self.output_tokens as f64 / (self.eval_ns as f64 / 1e9)
        }
    }
}

#[derive(Clone)]
pub struct Ollama {
    pub base: String,
    http: reqwest::Client,
    caps: Arc<Mutex<HashMap<String, Vec<String>>>>,
    /// When set, chat runs on the local llama.cpp GPU engine instead (see `llamacpp`).
    gpu: Option<crate::llamacpp::Settings>,
}

impl Ollama {
    pub fn new(base: &str) -> Self {
        Self {
            base: base.trim_end_matches('/').to_string(),
            http: reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(5))
                .build()
                .expect("http client"),
            caps: Default::default(),
            gpu: None,
        }
    }

    /// The client for the configured engine: Ollama alone, or chat on the llama.cpp GPU engine.
    pub fn for_config(cfg: &crate::config::Config) -> Self {
        let mut o = Self::new(&cfg.ollama_url);
        if cfg.engine == "llamacpp" {
            o.gpu = Some(crate::llamacpp::Settings { path: cfg.llamacpp_path.clone(), port: cfg.llamacpp_port, num_ctx: cfg.num_ctx });
        }
        o
    }

    /// The GGUF file behind an Ollama model (its Modelfile's `FROM` blob).
    pub async fn gguf_path(&self, model: &str) -> Result<std::path::PathBuf> {
        let r = self.http.post(self.url("/api/show")).json(&json!({ "model": model })).send().await?;
        let v: Value = Self::check(r).await?.json().await?;
        v["modelfile"]
            .as_str()
            .unwrap_or("")
            .lines()
            .filter_map(|l| l.strip_prefix("FROM "))
            .map(|p| std::path::PathBuf::from(p.trim()))
            .find(|p| p.is_file())
            .ok_or_else(|| anyhow!("no local GGUF file found for {model}"))
    }

    /// The GPU engine for this request, unless it carries images (those need Ollama's vision support).
    fn gpu_for(&self, messages: &[Message]) -> Option<&crate::llamacpp::Settings> {
        self.gpu.as_ref().filter(|_| messages.iter().all(|m| m.images.is_empty()))
    }

    fn url(&self, p: &str) -> String {
        format!("{}{}", self.base, p)
    }

    async fn check(resp: reqwest::Response) -> Result<reqwest::Response> {
        if resp.status().is_success() {
            return Ok(resp);
        }
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        let msg = serde_json::from_str::<Value>(&body)
            .ok()
            .and_then(|v| v["error"].as_str().map(String::from))
            .unwrap_or(body);
        bail!("Ollama {status}: {msg}")
    }

    pub async fn version(&self) -> Result<String> {
        let v: Value = self.http.get(self.url("/api/version")).send().await?.json().await?;
        Ok(v["version"].as_str().unwrap_or("?").to_string())
    }

    pub async fn tags(&self) -> Result<Value> {
        let r = Self::check(self.http.get(self.url("/api/tags")).send().await?).await?;
        Ok(r.json::<Value>().await?["models"].clone())
    }

    pub async fn ps(&self) -> Result<Value> {
        let r = Self::check(self.http.get(self.url("/api/ps")).send().await?).await?;
        Ok(r.json::<Value>().await?["models"].clone())
    }

    /// Whether the model is already in memory (otherwise the next request starts with a load).
    pub async fn is_loaded(&self, model: &str) -> bool {
        if self.gpu.is_some() {
            return crate::llamacpp::is_loaded(model).await;
        }
        let ps = self.ps().await.unwrap_or_default();
        ps.as_array().into_iter().flatten().any(|m| m["name"].as_str() == Some(model) || m["model"].as_str() == Some(model))
    }

    /// Capabilities reported by `/api/show` ("completion", "tools", "thinking", "vision", "embedding"). Cached.
    /// Adds "always_thinks" for thinking-only models whose template opens `<think>` itself.
    pub async fn capabilities(&self, model: &str) -> Vec<String> {
        if let Some(c) = self.caps.lock().unwrap().get(model) {
            return c.clone();
        }
        let caps: Vec<String> = async {
            let r = self.http.post(self.url("/api/show")).json(&json!({ "model": model })).send().await?;
            let v: Value = Self::check(r).await?.json().await?;
            let mut caps: Vec<String> = v["capabilities"]
                .as_array()
                .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                .unwrap_or_default();
            if caps.iter().any(|c| c == "thinking") && forces_thinking(v["template"].as_str().unwrap_or("")) {
                caps.push("always_thinks".into());
            }
            Ok::<_, anyhow::Error>(caps)
        }
        .await
        .unwrap_or_default();
        self.caps.lock().unwrap().insert(model.to_string(), caps.clone());
        caps
    }

    pub async fn chat_stream(
        &self,
        req: ChatRequest<'_>,
        cancel: &AtomicBool,
        mut on: impl FnMut(Delta),
    ) -> Result<ChatResult> {
        if let Some(g) = self.gpu_for(req.messages) {
            return crate::llamacpp::chat_stream(g, self, req, cancel, on).await;
        }
        let mut body = json!({
            "model": req.model,
            "messages": req.messages,
            "stream": true,
            "options": with_threads(req.options),
            "keep_alive": req.keep_alive,
        });
        if let Some(t) = req.tools {
            if !t.is_empty() {
                body["tools"] = json!(t);
            }
        }
        if let Some(f) = req.format {
            body["format"] = f;
        }
        if let Some(t) = req.think {
            body["think"] = t;
        }
        let resp = Self::check(self.http.post(self.url("/api/chat")).json(&body).send().await?).await?;
        let mut stream = resp.bytes_stream();
        let mut buf: Vec<u8> = Vec::new();
        let mut out = ChatResult { message: Message::assistant(""), ..Default::default() };
        let mut thinking = String::new();

        while let Some(chunk) = stream.next().await {
            if cancel.load(Ordering::Relaxed) {
                bail!("cancelled");
            }
            buf.extend_from_slice(&chunk?);
            while let Some(pos) = buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = buf.drain(..=pos).collect();
                let line = String::from_utf8_lossy(&line);
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                let v: Value = serde_json::from_str(line)?;
                if let Some(e) = v["error"].as_str() {
                    bail!("{e}");
                }
                let m = &v["message"];
                if let Some(t) = m["thinking"].as_str() {
                    if !t.is_empty() {
                        thinking.push_str(t);
                        on(Delta::Thinking(t));
                    }
                }
                if let Some(c) = m["content"].as_str() {
                    if !c.is_empty() {
                        out.message.content.push_str(c);
                        on(Delta::Content(c));
                    }
                }
                if let Some(calls) = m["tool_calls"].as_array() {
                    for c in calls {
                        if let Ok(tc) = serde_json::from_value::<ToolCall>(c.clone()) {
                            out.message.tool_calls.push(tc);
                        }
                    }
                }
                if v["done"].as_bool() == Some(true) {
                    out.prompt_tokens = v["prompt_eval_count"].as_u64().unwrap_or(0);
                    out.output_tokens = v["eval_count"].as_u64().unwrap_or(0);
                    out.eval_ns = v["eval_duration"].as_u64().unwrap_or(0);
                    out.prompt_eval_ns = v["prompt_eval_duration"].as_u64().unwrap_or(0);
                    out.load_ns = v["load_duration"].as_u64().unwrap_or(0);
                    out.done_reason = v["done_reason"].as_str().unwrap_or("").to_string();
                }
            }
        }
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
    pub async fn chat_json(&self, model: &str, messages: &[Message], schema: Value, options: Value) -> Result<Value> {
        let mut body = json!({
            "model": model, "messages": messages, "stream": false,
            "format": schema, "options": with_threads(options),
        });
        // Thinking models reason by default; for short structured helpers that is minutes of hidden work on CPU.
        // Thinking-only models reason anyway; asking for it keeps the reasoning out of the JSON.
        let caps = self.capabilities(model).await;
        let think = caps.iter().any(|c| c == "thinking").then(|| json!(caps.iter().any(|c| c == "always_thinks")));
        if let Some(t) = &think {
            body["think"] = t.clone();
        }
        let content = if let Some(g) = self.gpu_for(messages) {
            let req = ChatRequest { model, messages, tools: None, format: Some(body["format"].clone()), think, options: body["options"].clone(), keep_alive: "" };
            crate::llamacpp::chat_json(g, self, req).await?
        } else {
            let r = Self::check(self.http.post(self.url("/api/chat")).json(&body).send().await?).await?;
            let v: Value = r.json().await?;
            v["message"]["content"].as_str().unwrap_or("").to_string()
        };
        let content = content.as_str();
        parse_json_loose(content).ok_or_else(|| anyhow!("model did not return valid JSON: {content}"))
    }

    pub async fn embed(&self, model: &str, input: &[String]) -> Result<Vec<Vec<f32>>> {
        let r = self
            .http
            .post(self.url("/api/embed"))
            .json(&json!({ "model": model, "input": input, "truncate": true }))
            .send()
            .await?;
        let v: Value = Self::check(r).await?.json().await?;
        Ok(serde_json::from_value(v["embeddings"].clone())?)
    }

    pub async fn pull(&self, model: &str, mut on: impl FnMut(&str, u64, u64)) -> Result<()> {
        let r = self
            .http
            .post(self.url("/api/pull"))
            .json(&json!({ "model": model, "stream": true }))
            .send()
            .await?;
        let mut stream = Self::check(r).await?.bytes_stream();
        let mut buf = Vec::new();
        while let Some(chunk) = stream.next().await {
            buf.extend_from_slice(&chunk?);
            while let Some(pos) = buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = buf.drain(..=pos).collect();
                if let Ok(v) = serde_json::from_slice::<Value>(&line) {
                    if let Some(e) = v["error"].as_str() {
                        bail!("{e}");
                    }
                    on(
                        v["status"].as_str().unwrap_or(""),
                        v["completed"].as_u64().unwrap_or(0),
                        v["total"].as_u64().unwrap_or(0),
                    );
                }
            }
        }
        Ok(())
    }

    pub async fn delete(&self, model: &str) -> Result<()> {
        let r = self.http.delete(self.url("/api/delete")).json(&json!({ "model": model })).send().await?;
        Self::check(r).await?;
        Ok(())
    }
}

/// Accept raw JSON, fenced JSON, or JSON embedded in prose.
pub fn parse_json_loose(s: &str) -> Option<Value> {
    let s = s.trim();
    if let Ok(v) = serde_json::from_str(s) {
        return Some(v);
    }
    let start = s.find(['{', '['])?;
    let end = s.rfind(['}', ']'])?;
    if end <= start {
        return None;
    }
    serde_json::from_str(&s[start..=end]).ok()
}

/// CPU threads for local inference: half the physical cores (hyper-threaded CPUs report twice as
/// many), so a running model does not take the whole machine.
pub fn balanced_threads() -> usize {
    let logical = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    (logical / 4).clamp(2, 4)
}

/// Options with `num_thread` set unless the caller chose one. Every call uses the same value, since
/// a different one makes Ollama reload the model.
fn with_threads(mut options: Value) -> Value {
    if let Some(o) = options.as_object_mut() {
        o.entry("num_thread").or_insert(json!(balanced_threads()));
    }
    options
}

/// A template that opens `<think>` outside a `<think>…</think>` pair starts every answer in reasoning,
/// so `think: false` cannot turn it off; it only stops Ollama from separating the reasoning.
fn forces_thinking(template: &str) -> bool {
    let re = regex::Regex::new(r"(?s)<think>.*?</think>").unwrap();
    re.replace_all(template, "").contains("<think>")
}

/// Reasoning that leaked into the content (`…</think>answer`, with or without the opening tag).
pub(crate) fn split_think(content: &str) -> Option<(String, String)> {
    let (head, answer) = content.split_once("</think>")?;
    let head = head.trim_start();
    if head.contains("<think>") && !head.starts_with("<think>") {
        return None;
    }
    Some((head.trim_start_matches("<think>").trim().to_string(), answer.trim_start().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_templates_that_force_thinking() {
        let pair = "{{ if .Thinking }}<think>{{ .Thinking }}</think>{{ end }}";
        let forced = format!("{pair}<|im_start|>assistant\n<think>\n{{{{ end }}}}");
        let optional = format!("{pair}<|im_start|>assistant\n{{{{ if and $.IsThinkSet (not $.Think) -}}}}\n<think>\n\n</think>\n\n{{{{ end -}}}}");
        assert!(forces_thinking(&forced));
        assert!(!forces_thinking(&optional));
        assert!(!forces_thinking("{{ .Prompt }}"));
    }

    #[test]
    fn splits_leaked_reasoning() {
        assert_eq!(split_think("Okay, the user said hola.\n</think>\n\n¡Hola!"), Some(("Okay, the user said hola.".into(), "¡Hola!".into())));
        assert_eq!(split_think("<think>hmm</think>Hi"), Some(("hmm".into(), "Hi".into())));
        assert_eq!(split_think("Use the <think> tag like <think>x</think>"), None);
        assert_eq!(split_think("¡Hola!"), None);
    }
}
