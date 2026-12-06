use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Stable session ID: `<prefix>:<source id>`, for example `cc:abc-123`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct SessionId(String);

impl SessionId {
    pub fn new(prefix: &str, source_id: &str) -> SessionId {
        SessionId(format!("{prefix}:{source_id}"))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// File-system safe form: `:` becomes `_`.
    pub fn file_stem(&self) -> String {
        self.0.replace(':', "_")
    }
}
