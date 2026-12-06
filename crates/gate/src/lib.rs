#![forbid(unsafe_code)]
//! The gate: every export passes here. It suggests sessions for a request,
//! keeps the 3-session limit, expires old requests, and renders the text
//! that leaves. Nothing leaves without a user's approval.

mod pack;

pub use pack::{PackOptions, Preview, render};

use carryover_clean::{KindSet, Redactor};
use carryover_format::{AuditEvent, Request, RequestStatus, Session, SessionId, Turn};
use carryover_store::{Store, StoreError};
use jiff::{SignedDuration, Timestamp};
use sha2::{Digest, Sha256};
use std::io::Read;

pub const MAX_SESSIONS: usize = 3;
pub const REQUEST_TTL: SignedDuration = SignedDuration::from_mins(10);
pub const FETCH_TTL: SignedDuration = SignedDuration::from_mins(10);
pub const MAX_QUERY_CHARS: usize = 500;
pub const MAX_REASON_CHARS: usize = 500;
pub const MAX_PENDING_PER_CLIENT: usize = 5;
pub const MAX_PACK_CHARS: usize = 200_000;

/// Error messages never hold session text.
#[derive(Debug, thiserror::Error)]
pub enum GateError {
    #[error("query or reason is longer than 500 characters")]
    TooLong,
    #[error("too many pending requests from this client")]
    TooManyPending,
    #[error("at most 3 sessions per export")]
    TooMany,
    #[error("choose at least one session")]
    Empty,
    #[error("unknown session {0}")]
    UnknownSession(String),
    #[error("unknown request")]
    UnknownRequest,
    #[error("this request is no longer pending")]
    NotPending,
    #[error("the sessions changed after the preview")]
    Changed,
    #[error("redaction check failed")]
    RedactionCheck,
    #[error("store error")]
    Store(#[from] StoreError),
    #[error("io error")]
    Io(#[from] std::io::Error),
}

impl GateError {
    fn kind(&self) -> &'static str {
        match self {
            GateError::Store(_) => "store",
            GateError::Io(_) => "io",
            GateError::RedactionCheck => "redaction_check",
            _ => "other",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fetch {
    Pending,
    Blocked,
    Expired,
    Approved(String),
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// `bytes` random bytes from `/dev/urandom`, as hex.
pub fn random_hex(bytes: usize) -> std::io::Result<String> {
    let mut buf = vec![0u8; bytes];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut buf)?;
    Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
}

/// Client names come from the client itself: keep `[A-Za-z0-9._-]`, 64 max.
pub fn sanitize_client(name: &str) -> String {
    let s: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .take(64)
        .collect();
    if s.is_empty() {
        "unknown".to_string()
    } else {
        s
    }
}

fn ids_text(ids: &[SessionId]) -> String {
    ids.iter()
        .map(SessionId::as_str)
        .collect::<Vec<_>>()
        .join(",")
}

pub struct Gate<'a> {
    store: &'a Store,
    redactor: Redactor,
}

impl<'a> Gate<'a> {
    pub fn new(store: &'a Store, redactor: Redactor) -> Gate<'a> {
        Gate { store, redactor }
    }

    fn audit(&self, request: Option<&str>, event: &str, detail: String) -> Result<(), GateError> {
        self.store.audit(&AuditEvent {
            ts: Timestamp::now(),
            request: request.map(str::to_string),
            event: event.to_string(),
            detail,
        })?;
        Ok(())
    }

    /// Expire pending requests older than `REQUEST_TTL`, and approved ones
    /// decided more than `FETCH_TTL` ago (their content is deleted).
    pub fn sweep(&self) -> Result<usize, GateError> {
        let now = Timestamp::now();
        let mut n = 0;
        for r in self.store.requests(Some(RequestStatus::Pending), 100_000)? {
            if now.duration_since(r.created) > REQUEST_TTL {
                self.expire(&r.id)?;
                n += 1;
            }
        }
        for r in self
            .store
            .requests(Some(RequestStatus::Approved), 100_000)?
        {
            if r.decided.is_some_and(|d| now.duration_since(d) > FETCH_TTL) {
                self.expire(&r.id)?;
                n += 1;
            }
        }
        Ok(n)
    }

    fn expire(&self, id: &str) -> Result<(), GateError> {
        self.store.set_status(id, RequestStatus::Expired)?;
        self.audit(Some(id), "expired", String::new())
    }

    /// Queue a request. Returns only its ID: nothing about the store leaves.
    pub fn request_context(
        &self,
        client: &str,
        query: &str,
        reason: &str,
    ) -> Result<String, GateError> {
        self.sweep()?;
        if query.chars().count() > MAX_QUERY_CHARS || reason.chars().count() > MAX_REASON_CHARS {
            return Err(GateError::TooLong);
        }
        let client = sanitize_client(client);
        if self.store.pending_count(&client)? >= MAX_PENDING_PER_CLIENT {
            return Err(GateError::TooManyPending);
        }
        let sessions = self.suggest(query)?;
        let id = format!("r_{}", random_hex(8)?);
        self.store.insert_request(&Request {
            id: id.clone(),
            client: client.clone(),
            reason: reason.to_string(),
            query: query.to_string(),
            sessions: sessions.clone(),
            status: RequestStatus::Pending,
            created: Timestamp::now(),
            decided: None,
            sent_hash: None,
        })?;
        self.audit(
            Some(&id),
            "created",
            format!("client={client} suggested={}", sessions.len()),
        )?;
        Ok(id)
    }

    /// Up to 3 distinct sessions from a local search, private ones skipped.
    pub fn suggest(&self, query: &str) -> Result<Vec<SessionId>, GateError> {
        let private: Vec<SessionId> = self
            .store
            .list_sessions()?
            .into_iter()
            .filter(|s| s.private)
            .map(|s| s.id)
            .collect();
        let mut out: Vec<SessionId> = Vec::new();
        for hit in self.store.search(query, 50)? {
            if out.len() == MAX_SESSIONS {
                break;
            }
            if !private.contains(&hit.session) && !out.contains(&hit.session) {
                out.push(hit.session);
            }
        }
        Ok(out)
    }

    fn checked(sessions: &[SessionId]) -> Result<Vec<SessionId>, GateError> {
        let mut ids: Vec<SessionId> = Vec::new();
        for s in sessions {
            if !ids.contains(s) {
                ids.push(s.clone());
            }
        }
        if ids.is_empty() {
            return Err(GateError::Empty);
        }
        if ids.len() > MAX_SESSIONS {
            return Err(GateError::TooMany);
        }
        Ok(ids)
    }

    /// Render and check. Fails closed: any redaction hit left in the
    /// output is an error.
    fn render_checked(&self, ids: &[SessionId], opts: PackOptions) -> Result<Preview, GateError> {
        let mut items: Vec<(Session, Vec<Turn>)> = Vec::new();
        for id in ids {
            match self.store.session(id)? {
                Some(st) => items.push(st),
                None => return Err(GateError::UnknownSession(id.as_str().to_string())),
            }
        }
        let facts = self.store.facts_for(ids)?;
        let p = render(&items, &facts, opts, &self.redactor);
        if !self.redactor.redact(&p.text, KindSet::All).1.is_empty() {
            return Err(GateError::RedactionCheck);
        }
        Ok(p)
    }

    pub fn preview(&self, sessions: &[SessionId], opts: PackOptions) -> Result<Preview, GateError> {
        let ids = Self::checked(sessions)?;
        if let Some(id) = ids.iter().find(|id| !self.exists(id)) {
            return Err(GateError::UnknownSession(id.as_str().to_string()));
        }
        self.render_checked(&ids, opts)
    }

    fn exists(&self, id: &SessionId) -> bool {
        self.store
            .list_sessions()
            .map(|l| l.iter().any(|s| &s.id == id))
            .unwrap_or(false)
    }

    fn pending(&self, id: &str) -> Result<Request, GateError> {
        self.sweep()?;
        let r = self.store.request(id)?.ok_or(GateError::UnknownRequest)?;
        if r.status != RequestStatus::Pending {
            return Err(GateError::NotPending);
        }
        Ok(r)
    }

    /// Approve with the sessions the user chose. `seen_hash` is the hash of
    /// the preview the user saw: the text sent is exactly that text.
    pub fn approve(
        &self,
        id: &str,
        sessions: &[SessionId],
        opts: PackOptions,
        seen_hash: &str,
    ) -> Result<(), GateError> {
        self.pending(id)?;
        let ids = Self::checked(sessions)?;
        if let Some(bad) = ids.iter().find(|s| !self.exists(s)) {
            return Err(GateError::UnknownSession(bad.as_str().to_string()));
        }
        let p = match self.render_checked(&ids, opts) {
            Ok(p) => p,
            Err(e) => {
                self.store.set_status(id, RequestStatus::Blocked)?;
                self.audit(Some(id), "blocked", format!("error={}", e.kind()))?;
                return Err(e);
            }
        };
        if p.hash != seen_hash {
            return Err(GateError::Changed);
        }
        if !self.store.decide(
            id,
            RequestStatus::Approved,
            &ids,
            Some(&p.text),
            Some(&p.hash),
            Timestamp::now(),
        )? {
            return Err(GateError::NotPending);
        }
        self.audit(Some(id), "approved", Self::sent_detail(&ids, &p))
    }

    fn sent_detail(ids: &[SessionId], p: &Preview) -> String {
        format!(
            "sessions={} sha256={} bytes={}",
            ids_text(ids),
            p.hash.trim_start_matches("sha256:"),
            p.text.len()
        )
    }

    pub fn block(&self, id: &str) -> Result<(), GateError> {
        let r = self.pending(id)?;
        if !self.store.decide(
            id,
            RequestStatus::Blocked,
            &r.sessions,
            None,
            None,
            Timestamp::now(),
        )? {
            return Err(GateError::NotPending);
        }
        self.audit(Some(id), "blocked", "by=user".to_string())
    }

    /// The user's own export from the UI (paste pack). Recorded as an
    /// approved request with client `paste`.
    pub fn export_paste(
        &self,
        sessions: &[SessionId],
        opts: PackOptions,
        seen_hash: &str,
    ) -> Result<Preview, GateError> {
        self.sweep()?;
        let p = self.preview(sessions, opts)?;
        if p.hash != seen_hash {
            return Err(GateError::Changed);
        }
        let ids = Self::checked(sessions)?;
        let id = format!("r_{}", random_hex(8)?);
        let now: Timestamp = Timestamp::now();
        self.store.insert_request(&Request {
            id: id.clone(),
            client: "paste".to_string(),
            reason: String::new(),
            query: String::new(),
            sessions: ids.clone(),
            status: RequestStatus::Pending,
            created: now,
            decided: None,
            sent_hash: None,
        })?;
        self.store
            .decide(&id, RequestStatus::Approved, &ids, None, Some(&p.hash), now)?;
        self.audit(Some(&id), "paste", Self::sent_detail(&ids, &p))?;
        Ok(p)
    }

    pub fn get_approved(&self, id: &str) -> Result<Fetch, GateError> {
        self.sweep()?;
        let r = self.store.request(id)?.ok_or(GateError::UnknownRequest)?;
        Ok(match r.status {
            RequestStatus::Pending => Fetch::Pending,
            RequestStatus::Blocked => Fetch::Blocked,
            RequestStatus::Expired => Fetch::Expired,
            RequestStatus::Approved => match self.store.request_content(id)? {
                None => Fetch::Expired,
                Some(text) => {
                    self.audit(
                        Some(id),
                        "sent",
                        format!(
                            "sha256={} bytes={}",
                            sha256_hex(text.as_bytes()),
                            text.len()
                        ),
                    )?;
                    Fetch::Approved(text)
                }
            },
        })
    }
}
