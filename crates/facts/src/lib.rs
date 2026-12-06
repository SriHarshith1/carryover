#![forbid(unsafe_code)]
//! Facts from stored sessions, through a local Ollama model only.

pub mod config;
pub mod extract;
pub mod http;
pub mod llm;
pub mod run;
#[cfg(feature = "test-support")]
pub mod testing;

pub use config::{Config, ConfigError, FactsConfig};
pub use llm::{LlmClient, LlmError, OllamaClient, Prompt, is_cloud_name};
pub use run::{RunError, RunReport, run_pending};
