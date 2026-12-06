use crate::FormatError;
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};

/// Stable session ID: `<prefix>:<source id>`, for example `cc:abc-123`.
/// `Deserialize` checks the ID with `parse`, so an ID read from a client or
/// a file can never become a path outside the store.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, JsonSchema)]
#[serde(transparent)]
pub struct SessionId(String);

impl<'de> Deserialize<'de> for SessionId {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<SessionId, D::Error> {
        let s = String::deserialize(d)?;
        SessionId::parse(&s).map_err(serde::de::Error::custom)
    }
}

impl SessionId {
    pub fn new(prefix: &str, source_id: &str) -> SessionId {
        SessionId(format!("{prefix}:{source_id}"))
    }

    /// Check an ID from outside: `^[a-z]{1,8}:[A-Za-z0-9-]{1,64}$`.
    pub fn parse(s: &str) -> Result<SessionId, FormatError> {
        let Some((prefix, rest)) = s.split_once(':') else {
            return Err(FormatError::BadSessionId);
        };
        let prefix_ok =
            (1..=8).contains(&prefix.len()) && prefix.bytes().all(|b| b.is_ascii_lowercase());
        let rest_ok = (1..=64).contains(&rest.len())
            && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
        if prefix_ok && rest_ok {
            Ok(SessionId(s.to_string()))
        } else {
            Err(FormatError::BadSessionId)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// File-system safe form: `:` becomes `_`.
    pub fn file_stem(&self) -> String {
        self.0.replace(':', "_")
    }
}
