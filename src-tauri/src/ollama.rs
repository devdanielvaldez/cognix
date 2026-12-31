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
        }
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
        let ps = self.ps().await.unwrap_or_default();
        ps.as_array().into_iter().flatten().any(|m| m["name"].as_str() == Some(model) || m["model"].as_str() == Some(model))
    }

    /// Capabilities reported by `/api/show` ("completion", "tools", "thinking", "vision", "embedding"). Cached.
    pub async fn capabilities(&self, model: &str) -> Vec<String> {
        if let Some(c) = self.caps.lock().unwrap().get(model) {
            return c.clone();
        }
        let caps: Vec<String> = async {
            let r = self.http.post(self.url("/api/show")).json(&json!({ "model": model })).send().await?;
            let v: Value = Self::check(r).await?.json().await?;
            Ok::<_, anyhow::Error>(
                v["capabilities"]
                    .as_array()
                    .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                    .unwrap_or_default(),
            )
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
        let mut body = json!({
            "model": req.model,
            "messages": req.messages,
            "stream": true,
            "options": req.options,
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
        if !thinking.is_empty() {
            out.message.thinking = Some(thinking);
        }
        Ok(out)
    }

    /// Non-streaming structured call constrained by a JSON schema.
    pub async fn chat_json(&self, model: &str, messages: &[Message], schema: Value, options: Value) -> Result<Value> {
        let mut body = json!({
            "model": model, "messages": messages, "stream": false,
            "format": schema, "options": options,
        });
        // Thinking models reason by default; for short structured helpers that is minutes of hidden work on CPU.
        if self.capabilities(model).await.iter().any(|c| c == "thinking") {
            body["think"] = json!(false);
        }
        let r = Self::check(self.http.post(self.url("/api/chat")).json(&body).send().await?).await?;
        let v: Value = r.json().await?;
        let content = v["message"]["content"].as_str().unwrap_or("");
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
