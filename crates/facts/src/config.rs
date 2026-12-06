//! `<store>/config.toml`. A missing file means defaults.

use serde::Deserialize;
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read config.toml: {0}")]
    Io(#[from] std::io::Error),
    #[error("bad config.toml: {0}")]
    Parse(String),
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub facts: FactsConfig,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FactsConfig {
    pub auto: bool,
    pub model: Option<String>,
    pub url: String,
    pub num_ctx: u32,
    pub chunk_chars: usize,
    pub max_chunks: usize,
    pub timeout_secs: u64,
}

impl Default for FactsConfig {
    fn default() -> Self {
        FactsConfig {
            auto: false,
            model: None,
            url: "http://127.0.0.1:11434".to_string(),
            num_ctx: 16384,
            chunk_chars: 24000,
            max_chunks: 6,
            timeout_secs: 300,
        }
    }
}

impl Config {
    pub fn load(root: &Path) -> Result<Config, ConfigError> {
        let raw = match std::fs::read_to_string(root.join("config.toml")) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Config::default()),
            Err(e) => return Err(e.into()),
        };
        toml::from_str(&raw).map_err(|e| ConfigError::Parse(e.message().to_string()))
    }
}
