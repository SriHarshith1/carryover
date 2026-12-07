//! Export requests, the audit log and facts. These touch SQLite only, so they
//! do not take the `.lock` file: SQLite serialises them across processes.

use crate::{Store, StoreError, stamp};
use carryover_format::{AuditEvent, Fact, FactStatus, Request, RequestStatus, SessionId};
use jiff::Timestamp;
use rusqlite::{OptionalExtension, params};

fn parse<T: serde::de::DeserializeOwned>(json: &str) -> Result<T, StoreError> {
    Ok(serde_json::from_str(json)?)
}

/// What `apply_facts` changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Applied {
    pub inserted: usize,
    pub superseded: usize,
    /// `facts_pending` was cleared (the session did not change meanwhile).
    pub cleared: bool,
}

impl Store {
    pub fn insert_request(&self, r: &Request) -> Result<(), StoreError> {
        self.db.execute(
            "INSERT INTO requests(id, client, status, created, json) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                r.id,
                r.client,
                r.status.as_str(),
                stamp(r.created),
                serde_json::to_string(r)?
            ],
        )?;
        Ok(())
    }

    pub fn request(&self, id: &str) -> Result<Option<Request>, StoreError> {
        let json: Option<String> = self
            .db
            .query_row("SELECT json FROM requests WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?;
        json.map(|j| parse(&j)).transpose()
    }

    /// Newest first. `status: None` lists every status.
    pub fn requests(
        &self,
        status: Option<RequestStatus>,
        limit: usize,
    ) -> Result<Vec<Request>, StoreError> {
        let mut stmt = self.db.prepare(
            "SELECT json FROM requests WHERE (?1 IS NULL OR status = ?1) \
             ORDER BY created DESC, id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![status.map(|s| s.as_str()), limit as i64], |r| {
            r.get::<_, String>(0)
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(parse(&r?)?);
        }
        Ok(out)
    }

    pub fn pending_count(&self, client: &str) -> Result<usize, StoreError> {
        let n: i64 = self.db.query_row(
            "SELECT COUNT(*) FROM requests WHERE client = ?1 AND status = 'pending'",
            [client],
            |r| r.get(0),
        )?;
        Ok(n as usize)
    }

    /// Decide a pending request. Returns false (and changes nothing) when it
    /// is not pending any more, so a request is decided at most once.
    pub fn decide(
        &self,
        id: &str,
        status: RequestStatus,
        sessions: &[SessionId],
        content: Option<&str>,
        sent_hash: Option<&str>,
        at: Timestamp,
    ) -> Result<bool, StoreError> {
        let tx = self.db.unchecked_transaction()?;
        let json: Option<String> = tx
            .query_row(
                "SELECT json FROM requests WHERE id = ?1 AND status = 'pending'",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(json) = json else { return Ok(false) };
        let mut r: Request = parse(&json)?;
        r.status = status;
        r.sessions = sessions.to_vec();
        r.decided = Some(at);
        r.sent_hash = sent_hash.map(str::to_string);
        let n = tx.execute(
            "UPDATE requests SET status = ?1, json = ?2, content = ?3 \
             WHERE id = ?4 AND status = 'pending'",
            params![status.as_str(), serde_json::to_string(&r)?, content, id],
        )?;
        tx.commit()?;
        Ok(n == 1)
    }

    /// Move a request from `from` to `to`. Content is deleted unless `to`
    /// is `Approved`. Returns false (and changes nothing) when the request is
    /// no longer in `from`: another process decided it first.
    pub fn set_status(
        &self,
        id: &str,
        from: RequestStatus,
        to: RequestStatus,
    ) -> Result<bool, StoreError> {
        let tx = self.db.unchecked_transaction()?;
        let json: Option<String> = tx
            .query_row("SELECT json FROM requests WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?;
        let Some(json) = json else {
            return Err(StoreError::NotFound(id.to_string()));
        };
        let mut r: Request = parse(&json)?;
        r.status = to;
        let keep = to == RequestStatus::Approved;
        let n = tx.execute(
            "UPDATE requests SET status = ?1, json = ?2, \
             content = CASE WHEN ?3 THEN content ELSE NULL END \
             WHERE id = ?4 AND status = ?5",
            params![
                to.as_str(),
                serde_json::to_string(&r)?,
                keep,
                id,
                from.as_str()
            ],
        )?;
        tx.commit()?;
        Ok(n == 1)
    }

    pub fn request_content(&self, id: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .db
            .query_row("SELECT content FROM requests WHERE id = ?1", [id], |r| {
                r.get::<_, Option<String>>(0)
            })
            .optional()?
            .flatten())
    }

    pub fn audit(&self, e: &AuditEvent) -> Result<(), StoreError> {
        self.db.execute(
            "INSERT INTO audit(ts, request, event, detail) VALUES (?1, ?2, ?3, ?4)",
            params![stamp(e.ts), e.request, e.event, e.detail],
        )?;
        Ok(())
    }

    /// Newest first.
    pub fn audit_log(&self, limit: usize) -> Result<Vec<AuditEvent>, StoreError> {
        let mut stmt = self
            .db
            .prepare("SELECT ts, request, event, detail FROM audit ORDER BY seq DESC LIMIT ?1")?;
        let rows = stmt.query_map([limit as i64], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (ts, request, event, detail) = row?;
            let ts: Timestamp = ts
                .parse()
                .map_err(|e| StoreError::NotFound(format!("bad audit time: {e}")))?;
            out.push(AuditEvent {
                ts,
                request,
                event,
                detail,
            });
        }
        Ok(out)
    }

    pub fn insert_fact(&self, f: &Fact) -> Result<(), StoreError> {
        let status = match f.status {
            FactStatus::Active => "active",
            FactStatus::Superseded => "superseded",
        };
        self.db.execute(
            "INSERT OR REPLACE INTO facts(id, session, status, created, json) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                f.id,
                f.source.session.as_str(),
                status,
                stamp(f.created),
                serde_json::to_string(f)?
            ],
        )?;
        Ok(())
    }

    /// The newest turn a past facts run covered (`None`: never run).
    pub fn facts_last_turn(&self, id: &SessionId) -> Result<Option<String>, StoreError> {
        Ok(self
            .db
            .query_row(
                "SELECT facts_last_turn FROM sessions WHERE id = ?1",
                [id.as_str()],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten())
    }

    /// Active facts from the given sessions, oldest first.
    pub fn facts_for(&self, ids: &[SessionId]) -> Result<Vec<Fact>, StoreError> {
        let mut out = Vec::new();
        let mut stmt = self.db.prepare(
            "SELECT json FROM facts WHERE session = ?1 AND status = 'active' ORDER BY created",
        )?;
        for id in ids {
            let rows = stmt.query_map([id.as_str()], |r| r.get::<_, String>(0))?;
            for r in rows {
                out.push(parse::<Fact>(&r?)?);
            }
        }
        out.sort_by(|a, b| a.created.cmp(&b.created).then(a.id.cmp(&b.id)));
        Ok(out)
    }

    /// One transaction: insert `new`, mark each active `supersedes` target
    /// superseded, and clear `facts_pending` only if the session's source hash
    /// still equals `source_hash`; then also store `last_turn` (the newest
    /// turn the facts cover) when given. Then rewrite `facts.jsonl`.
    pub fn apply_facts(
        &self,
        id: &SessionId,
        source_hash: &str,
        new: &[Fact],
        last_turn: Option<&str>,
    ) -> Result<Applied, StoreError> {
        let tx = self.db.unchecked_transaction()?;
        let mut superseded = 0;
        for f in new {
            self.insert_fact(f)?;
            let Some(old) = &f.supersedes else { continue };
            let json: Option<String> = tx
                .query_row(
                    "SELECT json FROM facts WHERE id = ?1 AND status = 'active'",
                    [old],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(json) = json {
                let mut of: Fact = parse(&json)?;
                of.status = FactStatus::Superseded;
                tx.execute(
                    "UPDATE facts SET status = 'superseded', json = ?1 WHERE id = ?2",
                    params![serde_json::to_string(&of)?, old],
                )?;
                superseded += 1;
            }
        }
        let cleared = tx.execute(
            "UPDATE sessions SET facts_pending = 0, \
             facts_last_turn = COALESCE(?3, facts_last_turn) \
             WHERE id = ?1 AND source_hash = ?2",
            params![id.as_str(), source_hash, last_turn],
        )? == 1;
        tx.commit()?;
        self.rewrite_facts_file()?;
        Ok(Applied {
            inserted: new.len(),
            superseded,
            cleared,
        })
    }

    /// Newest `limit` active facts from all non-private sessions, newest first.
    pub fn active_facts(&self, limit: usize) -> Result<Vec<Fact>, StoreError> {
        let mut stmt = self.db.prepare(
            "SELECT f.json FROM facts f JOIN sessions s ON s.id = f.session \
             WHERE f.status = 'active' AND s.private = 0 \
             ORDER BY f.created DESC, f.id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit as i64], |r| r.get::<_, String>(0))?;
        rows.map(|r| parse::<Fact>(&r?)).collect()
    }

    /// Active facts of one session, oldest first.
    pub fn session_facts(&self, id: &SessionId) -> Result<Vec<Fact>, StoreError> {
        self.facts_for(std::slice::from_ref(id))
    }

    /// Write `facts.jsonl` from the database now.
    pub fn sync_facts_file(&self) -> Result<(), StoreError> {
        self.rewrite_facts_file()
    }

    /// `facts.jsonl`: every fact, active and superseded, oldest first.
    fn rewrite_facts_file(&self) -> Result<(), StoreError> {
        let mut stmt = self
            .db
            .prepare("SELECT json FROM facts ORDER BY created, id")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = String::new();
        for r in rows {
            out.push_str(&r?);
            out.push('\n');
        }
        crate::files::atomic_write(&self.root.join("facts.jsonl"), out.as_bytes())?;
        Ok(())
    }
}
