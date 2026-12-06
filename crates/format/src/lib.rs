#![forbid(unsafe_code)]

mod ids;
mod thread;

pub use ids::SessionId;
pub use thread::main_thread;

use chrono::{DateTime, Utc};
use schemars::{JsonSchema, schema_for};
use serde::{Deserialize, Serialize};

pub const FORMAT_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum FormatError {
    #[error("unsupported format version {found} (supported: {supported})")]
    UnsupportedVersion { found: u32, supported: u32 },
    #[error("bad session id")]
    BadSessionId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Manifest {
    pub format_version: u32,
    pub created: DateTime<Utc>,
    pub sources: Vec<SourceInfo>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SourceInfo {
    pub app: String,
    pub path: String,
    pub last_pull: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Ok,
    Partial,
    SourceMissing,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Session {
    pub id: SessionId,
    pub app: String,
    pub title: Option<String>,
    pub started: DateTime<Utc>,
    pub ended: DateTime<Utc>,
    pub folder: Option<String>,
    pub git_branch: Option<String>,
    pub models: Vec<String>,
    pub turns: u32,
    pub private: bool,
    pub status: SessionStatus,
    pub source_hash: String,
    /// Kept turn ID that ends the main thread.
    pub leaf: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    User,
    Assistant,
    ToolSummary,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Turn {
    pub session: SessionId,
    pub id: String,
    pub parent: Option<String>,
    pub role: Role,
    pub model: Option<String>,
    pub ts: DateTime<Utc>,
    pub text: String,
    pub sidechain: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SourceRef {
    pub session: SessionId,
    pub turn: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FactStatus {
    Active,
    Superseded,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Fact {
    pub id: String,
    pub text: String,
    pub kind: String,
    pub status: FactStatus,
    pub supersedes: Option<String>,
    pub source: SourceRef,
    pub created: DateTime<Utc>,
}

/// State of an export request. Also the audit trail of what left.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RequestStatus {
    Pending,
    Approved,
    Blocked,
    Expired,
}

impl RequestStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            RequestStatus::Pending => "pending",
            RequestStatus::Approved => "approved",
            RequestStatus::Blocked => "blocked",
            RequestStatus::Expired => "expired",
        }
    }
}

/// One export request (spec: the approvals record).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Request {
    pub id: String,
    pub client: String,
    pub reason: String,
    pub query: String,
    pub sessions: Vec<SessionId>,
    pub status: RequestStatus,
    pub created: DateTime<Utc>,
    pub decided: Option<DateTime<Utc>>,
    pub sent_hash: Option<String>,
}

/// One audit log line. `detail` holds IDs, counts and hashes only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AuditEvent {
    pub ts: DateTime<Utc>,
    pub request: Option<String>,
    pub event: String,
    pub detail: String,
}

pub fn check_version(m: &Manifest) -> Result<(), FormatError> {
    if m.format_version == FORMAT_VERSION {
        Ok(())
    } else {
        Err(FormatError::UnsupportedVersion {
            found: m.format_version,
            supported: FORMAT_VERSION,
        })
    }
}

/// One JSON object holding the schema of every public format type, keyed by type name.
pub fn json_schema() -> serde_json::Value {
    fn v<T: JsonSchema>() -> serde_json::Value {
        serde_json::to_value(schema_for!(T)).expect("schema serializes")
    }
    serde_json::json!({
        "title": "carryover format",
        "format_version": FORMAT_VERSION,
        "definitions": {
            "SessionId": v::<SessionId>(),
            "Manifest": v::<Manifest>(),
            "SourceInfo": v::<SourceInfo>(),
            "SessionStatus": v::<SessionStatus>(),
            "Session": v::<Session>(),
            "Role": v::<Role>(),
            "Turn": v::<Turn>(),
            "SourceRef": v::<SourceRef>(),
            "FactStatus": v::<FactStatus>(),
            "Fact": v::<Fact>(),
            "RequestStatus": v::<RequestStatus>(),
            "Request": v::<Request>(),
            "AuditEvent": v::<AuditEvent>(),
        }
    })
}
