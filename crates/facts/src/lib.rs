#![forbid(unsafe_code)]
//! Facts from stored sessions, through a local Ollama model only.

pub mod config;

pub use config::{Config, ConfigError, FactsConfig};
