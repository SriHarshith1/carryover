#![forbid(unsafe_code)]
//! Source adapters: find and read chat sessions of other tools.

mod claude_code;

pub use claude_code::{ClaudeCode, parse_transcript_bytes, source_session};

use jiff::Timestamp;
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum AdapterError {
    #[error("io error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceSession {
    pub source_id: String,
    pub path: PathBuf,
    /// `"sha256:" + lowercase hex` of the file bytes.
    pub hash: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RawPart {
    Text(String),
    Thinking,
    ToolUse {
        name: String,
        input: serde_json::Value,
    },
    ToolResult {
        is_error: bool,
        text: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RawKind {
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RawRecord {
    pub uuid: String,
    pub parent: Option<String>,
    pub ts: Timestamp,
    pub kind: RawKind,
    pub message_id: Option<String>,
    pub model: Option<String>,
    pub cwd: Option<String>,
    pub git_branch: Option<String>,
    pub sidechain: bool,
    pub parts: Vec<RawPart>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RawSession {
    pub source_id: String,
    pub records: Vec<RawRecord>,
    /// Parent link of every record that has a `uuid`, noise records included.
    pub parents: HashMap<String, Option<String>>,
    pub title: Option<String>,
    pub leaf: Option<String>,
    pub total_lines: u32,
    pub bad_lines: u32,
    pub unknown_types: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Discovery {
    pub sessions: Vec<SourceSession>,
    /// `.jsonl` files skipped because of an unsafe name.
    pub skipped: u32,
    /// Source ids of safely named `.jsonl` files that could not be read.
    /// They count in `skipped` too, but they still exist at the source.
    pub unreadable: Vec<String>,
}

pub trait SourceAdapter {
    fn app(&self) -> &'static str;
    fn prefix(&self) -> &'static str;
    fn discover(&self) -> Result<Discovery, AdapterError>;
    fn read(&self, s: &SourceSession) -> Result<RawSession, AdapterError>;
}
