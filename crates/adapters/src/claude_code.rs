use crate::{
    AdapterError, Discovery, RawKind, RawPart, RawRecord, RawSession, SourceAdapter, SourceSession,
};
use jiff::Timestamp;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

const NOISE_TYPES: &[&str] = &[
    "attachment",
    "file-history-snapshot",
    "cost-state",
    "mode",
    "permission-mode",
    "ai-title",
    "custom-title",
    "last-prompt",
    "system",
];

pub struct ClaudeCode {
    pub root: PathBuf,
}

impl ClaudeCode {
    /// Reads `CARRYOVER_CLAUDE_ROOT`, default `$HOME/.claude/projects`.
    pub fn from_env() -> ClaudeCode {
        let root = match std::env::var_os("CARRYOVER_CLAUDE_ROOT") {
            Some(r) => PathBuf::from(r),
            None => PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                .join(".claude")
                .join("projects"),
        };
        ClaudeCode { root }
    }
}

fn io_err(path: &Path) -> impl FnOnce(std::io::Error) -> AdapterError + '_ {
    move |source| AdapterError::Io {
        path: path.to_path_buf(),
        source,
    }
}

fn safe_stem(path: &Path) -> Option<String> {
    if path.extension()?.to_str()? != "jsonl" {
        return None;
    }
    let stem = path.file_stem()?.to_str()?;
    let ok = !stem.is_empty()
        && stem.len() <= 64
        && stem.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    ok.then(|| stem.to_string())
}

fn hash_file(path: &Path) -> Result<String, AdapterError> {
    let mut r = BufReader::new(File::open(path).map_err(io_err(path))?);
    let mut h = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = r.read(&mut buf).map_err(io_err(path))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    let mut s = String::from("sha256:");
    for b in h.finalize() {
        s.push_str(&format!("{b:02x}"));
    }
    Ok(s)
}

/// `Ok(None)` when the file name is unsafe.
pub fn source_session(path: &Path) -> Result<Option<SourceSession>, AdapterError> {
    let Some(source_id) = safe_stem(path) else {
        return Ok(None);
    };
    Ok(Some(SourceSession {
        source_id,
        path: path.to_path_buf(),
        hash: hash_file(path)?,
    }))
}

impl SourceAdapter for ClaudeCode {
    fn app(&self) -> &'static str {
        "claude-code"
    }

    fn prefix(&self) -> &'static str {
        "cc"
    }

    fn discover(&self) -> Result<Discovery, AdapterError> {
        let mut d = Discovery {
            sessions: Vec::new(),
            skipped: 0,
            unreadable: Vec::new(),
        };
        let top = match std::fs::read_dir(&self.root) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(d),
            Err(e) => return Err(io_err(&self.root)(e)),
        };
        let mut dirs: Vec<PathBuf> = top
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();
        for dir in dirs {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                d.skipped += 1;
                continue;
            };
            let mut files: Vec<PathBuf> = entries
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "jsonl"))
                .collect();
            files.sort();
            for f in files {
                match source_session(&f) {
                    Ok(Some(s)) => d.sessions.push(s),
                    Ok(None) => d.skipped += 1,
                    Err(_) => {
                        d.skipped += 1;
                        if let Some(id) = safe_stem(&f) {
                            d.unreadable.push(id);
                        }
                    }
                }
            }
        }
        Ok(d)
    }

    fn read(&self, s: &SourceSession) -> Result<RawSession, AdapterError> {
        let r = BufReader::new(File::open(&s.path).map_err(io_err(&s.path))?);
        parse_lines(r, &s.source_id).map_err(io_err(&s.path))
    }
}

/// Parse transcript bytes in memory. For the fuzz targets.
#[doc(hidden)]
pub fn parse_transcript_bytes(bytes: &[u8]) -> RawSession {
    parse_lines(bytes, "fuzz").expect("reading from memory cannot fail")
}

fn parse_lines<R: BufRead>(mut r: R, source_id: &str) -> std::io::Result<RawSession> {
    {
        let mut raw = RawSession {
            source_id: source_id.to_string(),
            records: Vec::new(),
            parents: HashMap::new(),
            title: None,
            leaf: None,
            total_lines: 0,
            bad_lines: 0,
            unknown_types: 0,
        };
        let (mut ai_title, mut custom_title) = (None, None);
        let mut bytes = Vec::new();
        loop {
            bytes.clear();
            if r.read_until(b'\n', &mut bytes)? == 0 {
                break;
            }
            let line = String::from_utf8_lossy(&bytes);
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            raw.total_lines += 1;
            let Ok(v) = serde_json::from_str::<Value>(line) else {
                raw.bad_lines += 1;
                continue;
            };
            let Some(ty) = v.get("type").and_then(Value::as_str) else {
                raw.bad_lines += 1;
                continue;
            };
            if let Some(uuid) = v.get("uuid").and_then(Value::as_str) {
                raw.parents
                    .insert(uuid.to_string(), str_of(&v, "parentUuid"));
            }
            match ty {
                "user" | "assistant" => match record(&v, ty) {
                    Some(rec) => raw.records.push(rec),
                    None => raw.bad_lines += 1,
                },
                "ai-title" => ai_title = str_of(&v, "aiTitle").or(ai_title),
                "custom-title" => custom_title = str_of(&v, "customTitle").or(custom_title),
                "last-prompt" => raw.leaf = str_of(&v, "leafUuid").or(raw.leaf.take()),
                t if NOISE_TYPES.contains(&t) => {}
                _ => raw.unknown_types += 1,
            }
        }
        raw.title = custom_title.or(ai_title);
        Ok(raw)
    }
}

fn str_of(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_string)
}

fn record(v: &Value, ty: &str) -> Option<RawRecord> {
    let uuid = str_of(v, "uuid")?;
    let ts: Timestamp = v.get("timestamp")?.as_str()?.parse().ok()?;
    let msg = v.get("message")?;
    Some(RawRecord {
        uuid,
        parent: str_of(v, "parentUuid"),
        ts,
        kind: if ty == "user" {
            RawKind::User
        } else {
            RawKind::Assistant
        },
        message_id: str_of(msg, "id"),
        model: str_of(msg, "model"),
        cwd: str_of(v, "cwd"),
        git_branch: str_of(v, "gitBranch"),
        sidechain: v
            .get("isSidechain")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        parts: parts(msg.get("content")),
    })
}

fn parts(content: Option<&Value>) -> Vec<RawPart> {
    match content {
        Some(Value::String(s)) => vec![RawPart::Text(s.clone())],
        Some(Value::Array(a)) => a.iter().filter_map(part).collect(),
        _ => Vec::new(),
    }
}

fn part(p: &Value) -> Option<RawPart> {
    match p.get("type")?.as_str()? {
        "text" => Some(RawPart::Text(str_of(p, "text")?)),
        "thinking" | "redacted_thinking" => Some(RawPart::Thinking),
        "tool_use" => Some(RawPart::ToolUse {
            name: str_of(p, "name")?,
            input: p.get("input").cloned().unwrap_or(Value::Null),
        }),
        "tool_result" => Some(RawPart::ToolResult {
            is_error: p.get("is_error").and_then(Value::as_bool).unwrap_or(false),
            text: match p.get("content") {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Array(a)) => a
                    .iter()
                    .filter(|x| x.get("type").and_then(Value::as_str) == Some("text"))
                    .filter_map(|x| x.get("text").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join("\n"),
                _ => String::new(),
            },
        }),
        _ => None,
    }
}
