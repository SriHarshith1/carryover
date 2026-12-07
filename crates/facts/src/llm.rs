//! The LLM client trait and the local Ollama client.

use crate::FactsConfig;
use crate::http::{parse_loopback, request};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::time::Duration;

pub struct Prompt {
    pub system: String,
    pub user: String,
    pub schema: Value,
}

pub trait LlmClient: Send + Sync {
    /// Reachable, the model exists, and the model runs on this machine.
    fn check(&self) -> Result<(), LlmError>;
    /// The raw model text for one prompt.
    fn complete(&self, p: &Prompt) -> Result<String, LlmError>;
}

#[derive(Debug, thiserror::Error)]
pub enum LlmError {
    #[error("Ollama URL must be http://127.0.0.1:<port> or http://[::1]:<port>: {0}")]
    BadUrl(String),
    #[error("Ollama is not reachable")]
    Unreachable,
    #[error("Ollama timed out")]
    Timeout,
    #[error("no model set")]
    NoModel,
    #[error("model {0} is not pulled in Ollama")]
    ModelMissing(String),
    #[error("model {0} is an Ollama cloud model")]
    CloudModel(String),
    #[error("Ollama answered HTTP {0}")]
    Http(u16),
    #[error("bad answer from Ollama: {0}")]
    Protocol(&'static str),
}

impl LlmError {
    /// Short kind for logs. Never contains text.
    pub fn kind(&self) -> &'static str {
        match self {
            LlmError::BadUrl(_) => "bad_url",
            LlmError::Unreachable => "unreachable",
            LlmError::Timeout => "timeout",
            LlmError::NoModel => "no_model",
            LlmError::ModelMissing(_) => "model_missing",
            LlmError::CloudModel(_) => "cloud_model",
            LlmError::Http(_) => "http",
            LlmError::Protocol(_) => "protocol",
        }
    }
}

/// True for Ollama cloud model names (`x:cloud`, `x:120b-cloud`, `x-cloud`).
pub fn is_cloud_name(model: &str) -> bool {
    let model = model.to_ascii_lowercase();
    let tag = model.rsplit_once(':').map(|(_, t)| t).unwrap_or("");
    tag.contains("cloud") || model.ends_with("-cloud")
}

pub struct OllamaClient {
    addr: SocketAddr,
    model: String,
    num_ctx: u32,
    timeout: Duration,
}

impl OllamaClient {
    pub fn new(cfg: &FactsConfig) -> Result<OllamaClient, LlmError> {
        let addr = parse_loopback(&cfg.url)?;
        let model = cfg.model.clone().ok_or(LlmError::NoModel)?;
        if is_cloud_name(&model) {
            return Err(LlmError::CloudModel(model));
        }
        Ok(OllamaClient {
            addr,
            model,
            num_ctx: cfg.num_ctx,
            timeout: Duration::from_secs(cfg.timeout_secs.max(1)),
        })
    }

    fn post(&self, path: &str, body: &Value, t: Duration) -> Result<(u16, Value), LlmError> {
        let raw = serde_json::to_vec(body).map_err(|_| LlmError::Protocol("encode"))?;
        let (code, out) = request(self.addr, "POST", path, Some(&raw), t)?;
        if code != 200 {
            return Ok((code, Value::Null));
        }
        let v = serde_json::from_slice(&out).map_err(|_| LlmError::Protocol("bad_json"))?;
        Ok((code, v))
    }
}

impl LlmClient for OllamaClient {
    fn check(&self) -> Result<(), LlmError> {
        let t = self.timeout.min(Duration::from_secs(10));
        let (code, _) = request(self.addr, "GET", "/api/version", None, t)?;
        if code != 200 {
            return Err(LlmError::Http(code));
        }
        match self.post("/api/show", &json!({ "model": self.model }), t)? {
            (404, _) => Err(LlmError::ModelMissing(self.model.clone())),
            (200, v) if v.get("remote_host").is_some() || v.get("remote_model").is_some() => {
                Err(LlmError::CloudModel(self.model.clone()))
            }
            (200, _) => Ok(()),
            (code, _) => Err(LlmError::Http(code)),
        }
    }

    fn complete(&self, p: &Prompt) -> Result<String, LlmError> {
        let body = json!({
            "model": self.model,
            "messages": [
                { "role": "system", "content": p.system },
                { "role": "user", "content": p.user },
            ],
            "stream": false,
            "format": p.schema,
            "options": { "temperature": 0, "num_ctx": self.num_ctx },
        });
        match self.post("/api/chat", &body, self.timeout)? {
            (200, v) => v["message"]["content"]
                .as_str()
                .map(str::to_string)
                .ok_or(LlmError::Protocol("no_content")),
            (code, _) => Err(LlmError::Http(code)),
        }
    }
}
