#![forbid(unsafe_code)]
//! The gate: every export passes here. It suggests sessions for a request,
//! keeps the 3-session limit, expires old requests, and renders the text
//! that leaves. Nothing leaves without a user's approval.

mod pack;

pub use pack::{CUT_MARK, PackOptions, Preview, render};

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

/// The client name of the user's own paste exports. Reserved.
pub const PASTE_CLIENT: &str = "paste";

/// Client names come from the client itself: keep `[A-Za-z0-9._-]`, 64 max.
/// Empty and reserved names become `unknown`.
pub fn sanitize_client(name: &str) -> String {
    let s: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .take(64)
        .collect();
    if s.is_empty() || s.eq_ignore_ascii_case(PASTE_CLIENT) {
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
            if now.duration_since(r.created) > REQUEST_TTL
                && self.expire(&r.id, RequestStatus::Pending)?
            {
                n += 1;
            }
        }
        for r in self
            .store
            .requests(Some(RequestStatus::Approved), 100_000)?
        {
            // Paste rows hold no content: nothing to expire.
            if r.client != PASTE_CLIENT
                && r.decided.is_some_and(|d| now.duration_since(d) > FETCH_TTL)
                && self.expire(&r.id, RequestStatus::Approved)?
            {
                n += 1;
            }
        }
        Ok(n)
    }

    /// Expire `id` if it is still `from`. Audits only a real change, so a
    /// race with another process never rewrites a decision.
    fn expire(&self, id: &str, from: RequestStatus) -> Result<bool, GateError> {
        if !self.store.set_status(id, from, RequestStatus::Expired)? {
            return Ok(false);
        }
        self.audit(Some(id), "expired", String::new())?;
        Ok(true)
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
                if self
                    .store
                    .set_status(id, RequestStatus::Pending, RequestStatus::Blocked)?
                {
                    self.audit(Some(id), "blocked", format!("error={}", e.kind()))?;
                }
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

    /// The paste pack the user is about to copy. Writes nothing: call
    /// `record_paste` once the copy worked.
    pub fn paste_preview(
        &self,
        sessions: &[SessionId],
        opts: PackOptions,
        seen_hash: &str,
    ) -> Result<Preview, GateError> {
        let p = self.preview(sessions, opts)?;
        if p.hash != seen_hash {
            return Err(GateError::Changed);
        }
        Ok(p)
    }

    /// Record a paste the user copied: an approved request with client
    /// `paste` (no content kept) and a `paste` audit line.
    pub fn record_paste(&self, sessions: &[SessionId], p: &Preview) -> Result<(), GateError> {
        let ids = Self::checked(sessions)?;
        let id = format!("r_{}", random_hex(8)?);
        let now: Timestamp = Timestamp::now();
        self.store.insert_request(&Request {
            id: id.clone(),
            client: PASTE_CLIENT.to_string(),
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
        self.audit(Some(&id), "paste", Self::sent_detail(&ids, p))
    }

    /// Eval builds only: approve a pending request with its own suggested
    /// sessions, through the normal preview + approve path (so the audit log
    /// has the usual lines). Returns false when there was nothing to approve.
    #[cfg(feature = "eval-mode")]
    pub fn approve_suggested(&self, id: &str) -> Result<bool, GateError> {
        let r = self.pending(id)?;
        if r.sessions.is_empty() {
            return Ok(false);
        }
        let opts = PackOptions::default();
        let p = self.preview(&r.sessions, opts)?;
        self.approve(id, &r.sessions, opts, &p.hash)?;
        Ok(true)
    }

    /// Fetch for `client`: a request made by another client is unknown to it.
    pub fn get_approved(&self, id: &str, client: &str) -> Result<Fetch, GateError> {
        self.sweep()?;
        let r = self
            .store
            .request(id)?
            .filter(|r| r.client == client)
            .ok_or(GateError::UnknownRequest)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expire_after_block_writes_no_audit() {
        let dir = tempfile::tempdir().unwrap();
        let st = Store::open(dir.path()).unwrap();
        let g = Gate::new(&st, Redactor::builtin());
        let rid = g.request_context("a", "q", "r").unwrap();
        g.block(&rid).unwrap();
        // A sweep that read the list before the block now tries to expire it.
        g.expire(&rid, RequestStatus::Pending).unwrap();
        let log = st.audit_log(10).unwrap();
        assert!(!log.iter().any(|e| e.event == "expired"), "{log:?}");
        assert_eq!(
            st.request(&rid).unwrap().unwrap().status,
            RequestStatus::Blocked
        );
    }
}
