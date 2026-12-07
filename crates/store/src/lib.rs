#![forbid(unsafe_code)]

mod files;
mod log;
mod requests;
pub use log::log_event;
pub use requests::Applied;

use carryover_format::{
    FORMAT_VERSION, FormatError, Manifest, Session, SessionId, SessionStatus, SourceInfo, Turn,
    check_version,
};
use jiff::Timestamp;
use rusqlite::{Connection, OptionalExtension, params};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const SCHEMA: &str = include_str!("schema.sql");
const LOCK_POLL: Duration = Duration::from_millis(50);

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Format(#[from] FormatError),
    #[error("timed out waiting for the store lock")]
    LockTimeout,
    #[error("not found: {0}")]
    NotFound(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Upsert {
    Written,
    Unchanged,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit {
    pub session: SessionId,
    pub title: Option<String>,
    pub turn: String,
    pub snippet: String,
}

pub struct Store {
    root: PathBuf,
    db: Connection,
    lock_timeout: Option<Duration>,
    deadline: Option<Instant>,
    defer_index: std::cell::Cell<bool>,
    index_dirty: std::cell::Cell<bool>,
    index_writes: std::cell::Cell<usize>,
}

/// Add the columns a Plan 1 store lacks. `CREATE TABLE IF NOT EXISTS` keeps
/// an old table as it is, so new columns come in through `ALTER TABLE`.
fn migrate(db: &Connection) -> Result<(), StoreError> {
    let mut cols = Vec::new();
    {
        let mut stmt = db.prepare("PRAGMA table_info(sessions)")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
        for r in rows {
            cols.push(r?);
        }
    }
    for (name, ddl) in [
        (
            "private",
            "ALTER TABLE sessions ADD COLUMN private INTEGER NOT NULL DEFAULT 0",
        ),
        (
            "clean_version",
            "ALTER TABLE sessions ADD COLUMN clean_version INTEGER NOT NULL DEFAULT 1",
        ),
        (
            "facts_last_turn",
            "ALTER TABLE sessions ADD COLUMN facts_last_turn TEXT",
        ),
    ] {
        if !cols.iter().any(|c| c == name) {
            db.execute_batch(ddl)?;
        }
    }
    Ok(())
}

/// Stored session JSON, with `private` taken from its own column.
fn with_private(json: &str, private: bool) -> Result<Session, StoreError> {
    let mut s: Session = serde_json::from_str(json)?;
    s.private = private;
    Ok(s)
}

pub(crate) fn stamp(t: Timestamp) -> String {
    // Fixed 9-digit fraction: the SQL columns sort as text.
    format!(
        "{}.{:09}Z",
        t.strftime("%Y-%m-%dT%H:%M:%S"),
        t.subsec_nanosecond().max(0)
    )
}

impl Store {
    /// `CARRYOVER_HOME`, else `$HOME/.carryover`.
    pub fn home() -> PathBuf {
        if let Some(h) = std::env::var_os("CARRYOVER_HOME") {
            return PathBuf::from(h);
        }
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        home.join(".carryover")
    }

    pub fn open(root: &Path) -> Result<Store, StoreError> {
        Store::open_with_busy(root, Duration::from_millis(5000))
    }

    /// Like `open`, with a chosen SQLite busy timeout.
    pub fn open_with_busy(root: &Path, busy: Duration) -> Result<Store, StoreError> {
        files::refuse_foreign_dir(root)?;
        files::ensure_private_dir(root)?;
        // First open: two processes must not race on the manifest, the
        // schema or the migrations. A separate lock file: readers must still
        // open while a writer holds `.lock`.
        let open_lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join(".open.lock"))?;
        // Wait at most `busy`: the hook must never hang on a busy store.
        let start = Instant::now();
        loop {
            match open_lock.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) if start.elapsed() < busy => {
                    std::thread::sleep(LOCK_POLL.min(busy.saturating_sub(start.elapsed())));
                }
                Err(TryLockError::WouldBlock) => return Err(StoreError::LockTimeout),
                Err(TryLockError::Error(e)) => return Err(e.into()),
            }
        }
        let manifest_path = root.join("manifest.json");
        if manifest_path.exists() {
            let m: Manifest = serde_json::from_slice(&fs::read(&manifest_path)?)?;
            check_version(&m)?;
        } else {
            let m = Manifest {
                format_version: FORMAT_VERSION,
                created: Timestamp::now(),
                sources: vec![],
            };
            files::atomic_write(&manifest_path, &serde_json::to_vec_pretty(&m)?)?;
        }
        let never = root.join(".metadata_never_index");
        if !never.exists() {
            File::create(&never)?;
        }
        fs::create_dir_all(root.join("sessions"))?;
        let db = Connection::open(root.join("index.sqlite"))?;
        db.busy_timeout(busy)?;
        db.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()))?;
        db.execute_batch(SCHEMA)?;
        migrate(&db)?;
        drop(open_lock);
        Ok(Store {
            root: root.to_path_buf(),
            db,
            lock_timeout: None,
            deadline: None,
            defer_index: Default::default(),
            index_dirty: Default::default(),
            index_writes: Default::default(),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Give up waiting for the store lock after `d` (default: wait without limit).
    pub fn with_lock_timeout(mut self, d: Duration) -> Store {
        self.lock_timeout = Some(d);
        self
    }

    /// Stop every wait (store lock and SQLite busy timeout) at `deadline`.
    /// Takes precedence over `with_lock_timeout`.
    pub fn with_deadline(mut self, deadline: Instant) -> Store {
        self.deadline = Some(deadline);
        self
    }

    /// Take the exclusive `.lock`. The returned file holds the lock until it is dropped.
    /// With a timeout, poll every 50 ms and give up only after the deadline has passed.
    fn acquire(&self) -> Result<File, StoreError> {
        let f = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.root.join(".lock"))?;
        let limit = match self.deadline {
            Some(d) => {
                let left = d.saturating_duration_since(Instant::now());
                self.db.busy_timeout(left)?;
                Some(left)
            }
            None => self.lock_timeout,
        };
        let Some(limit) = limit else {
            f.lock()?;
            return Ok(f);
        };
        let start = Instant::now();
        loop {
            match f.try_lock() {
                Ok(()) => return Ok(f),
                Err(TryLockError::WouldBlock) => {
                    if start.elapsed() >= limit {
                        return Err(StoreError::LockTimeout);
                    }
                    std::thread::sleep(LOCK_POLL.min(limit.saturating_sub(start.elapsed())));
                }
                Err(TryLockError::Error(e)) => return Err(e.into()),
            }
        }
    }

    fn session_path(&self, id: &SessionId) -> PathBuf {
        self.root
            .join("sessions")
            .join(format!("{}.jsonl", id.file_stem()))
    }

    /// Write a session. Same source hash and same `clean_version`: unchanged.
    /// The `private` flag is never changed here (see `set_private`).
    pub fn upsert_session(
        &mut self,
        s: &Session,
        turns: &[Turn],
        clean_version: u32,
    ) -> Result<Upsert, StoreError> {
        let _guard = self.acquire()?;
        let old: Option<(String, String, u32)> = self
            .db
            .query_row(
                "SELECT source_hash, json, clean_version FROM sessions WHERE id = ?1",
                [s.id.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        if let Some((hash, old_json, old_version)) = &old
            && *hash == s.source_hash
            && *old_version == clean_version
        {
            // Same bytes. Only a status change (for example source_missing
            // back to ok) needs a write.
            let old_status = serde_json::from_str::<Session>(old_json)
                .map(|o| o.status)
                .ok();
            if old_status.as_ref() != Some(&s.status) {
                self.db.execute(
                    "UPDATE sessions SET json = ?1 WHERE id = ?2",
                    params![serde_json::to_string(s)?, s.id.as_str()],
                )?;
                self.rewrite_index()?;
            }
            return Ok(Upsert::Unchanged);
        }
        let mut body = Vec::new();
        for t in turns {
            serde_json::to_writer(&mut body, t)?;
            body.push(b'\n');
        }
        files::atomic_write(&self.session_path(&s.id), &body)?;
        let json = serde_json::to_string(s)?;
        let tx = self.db.transaction()?;
        tx.execute("DELETE FROM turns_fts WHERE session = ?1", [s.id.as_str()])?;
        {
            let mut ins =
                tx.prepare("INSERT INTO turns_fts(session, turn, text) VALUES (?1, ?2, ?3)")?;
            for t in turns {
                ins.execute(params![s.id.as_str(), t.id, t.text])?;
            }
        }
        tx.execute(
            "INSERT INTO sessions(id, json, source_hash, ended, facts_pending, clean_version) \
             VALUES (?1, ?2, ?3, ?4, 1, ?5) \
             ON CONFLICT(id) DO UPDATE SET json = excluded.json, \
             source_hash = excluded.source_hash, ended = excluded.ended, \
             facts_pending = 1, clean_version = excluded.clean_version",
            params![
                s.id.as_str(),
                json,
                s.source_hash,
                stamp(s.ended),
                clean_version
            ],
        )?;
        tx.commit()?;
        self.rewrite_index()?;
        Ok(Upsert::Written)
    }

    /// While on, upserts skip the `sessions.jsonl` rewrite; turning it off
    /// writes the index once if anything changed. For bulk pulls.
    pub fn defer_index(&mut self, on: bool) -> Result<(), StoreError> {
        self.defer_index.set(on);
        if !on && self.index_dirty.replace(false) {
            self.write_index()?;
        }
        Ok(())
    }

    /// How many times this handle wrote `sessions.jsonl`.
    #[doc(hidden)]
    pub fn index_writes(&self) -> usize {
        self.index_writes.get()
    }

    fn rewrite_index(&self) -> Result<(), StoreError> {
        if self.defer_index.get() {
            self.index_dirty.set(true);
            return Ok(());
        }
        self.write_index()
    }

    fn write_index(&self) -> Result<(), StoreError> {
        self.index_writes.set(self.index_writes.get() + 1);
        let mut out = String::new();
        for s in self.list_sessions()? {
            out.push_str(&serde_json::to_string(&s)?);
            out.push('\n');
        }
        files::atomic_write(&self.root.join("sessions.jsonl"), out.as_bytes())?;
        Ok(())
    }

    pub fn session(&self, id: &SessionId) -> Result<Option<(Session, Vec<Turn>)>, StoreError> {
        let row: Option<(String, bool)> = self
            .db
            .query_row(
                "SELECT json, private FROM sessions WHERE id = ?1",
                [id.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((json, private)) = row else {
            return Ok(None);
        };
        let session = with_private(&json, private)?;
        let text = fs::read_to_string(self.session_path(id))?;
        let turns = text
            .lines()
            .filter(|l| !l.is_empty())
            .map(serde_json::from_str)
            .collect::<Result<Vec<Turn>, _>>()?;
        Ok(Some((session, turns)))
    }

    pub fn list_sessions(&self) -> Result<Vec<Session>, StoreError> {
        let mut stmt = self
            .db
            .prepare("SELECT json, private FROM sessions ORDER BY ended DESC, id ASC")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)))?;
        let mut out = Vec::new();
        for r in rows {
            let (json, private) = r?;
            out.push(with_private(&json, private)?);
        }
        Ok(out)
    }

    /// Mark a session private (never suggested) or not. False if no such session.
    pub fn set_private(&self, id: &SessionId, private: bool) -> Result<bool, StoreError> {
        let _guard = self.acquire()?;
        let n = self.db.execute(
            "UPDATE sessions SET private = ?1 WHERE id = ?2",
            params![private, id.as_str()],
        )?;
        if n > 0 {
            self.rewrite_index()?;
        }
        Ok(n > 0)
    }

    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>, StoreError> {
        let q = query
            .split_whitespace()
            .map(|w| format!("\"{}\"", w.replace('"', "\"\"")))
            .collect::<Vec<_>>()
            .join(" ");
        if q.is_empty() {
            return Ok(vec![]);
        }
        let mut stmt = self.db.prepare(
            "SELECT turns_fts.session, turns_fts.turn, \
                    snippet(turns_fts, 2, '[', ']', '…', 12), s.json \
             FROM turns_fts JOIN sessions s ON s.id = turns_fts.session \
             WHERE turns_fts MATCH ?1 ORDER BY rank LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![q, limit as i64], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        let mut out = Vec::new();
        for r in rows {
            let (_, turn, snippet, json) = r?;
            let s: Session = serde_json::from_str(&json)?;
            out.push(SearchHit {
                session: s.id,
                title: s.title,
                turn,
                snippet,
            });
        }
        Ok(out)
    }

    pub fn mark_source_missing(
        &mut self,
        present: &[SessionId],
        app: &str,
    ) -> Result<u32, StoreError> {
        let _guard = self.acquire()?;
        let all = self.list_sessions()?;
        let tx = self.db.transaction()?;
        let mut n = 0;
        for mut s in all {
            if s.app != app || present.contains(&s.id) || s.status == SessionStatus::SourceMissing {
                continue;
            }
            s.status = SessionStatus::SourceMissing;
            tx.execute(
                "UPDATE sessions SET json = ?1 WHERE id = ?2",
                params![serde_json::to_string(&s)?, s.id.as_str()],
            )?;
            n += 1;
        }
        tx.commit()?;
        if n > 0 {
            self.rewrite_index()?;
        }
        Ok(n)
    }

    pub fn facts_pending(&self) -> Result<Vec<SessionId>, StoreError> {
        let mut stmt = self.db.prepare(
            "SELECT id FROM sessions WHERE facts_pending = 1 AND private = 0 \
             ORDER BY ended DESC, id ASC",
        )?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(serde_json::from_value(serde_json::Value::String(r?))?);
        }
        Ok(out)
    }

    pub fn set_last_pull(
        &mut self,
        app: &str,
        path: &str,
        at: Timestamp,
    ) -> Result<(), StoreError> {
        let _guard = self.acquire()?;
        let mp = self.root.join("manifest.json");
        let mut m: Manifest = serde_json::from_slice(&fs::read(&mp)?)?;
        match m
            .sources
            .iter_mut()
            .find(|s| s.app == app && s.path == path)
        {
            Some(s) => s.last_pull = Some(at),
            None => m.sources.push(SourceInfo {
                app: app.into(),
                path: path.into(),
                last_pull: Some(at),
            }),
        }
        files::atomic_write(&mp, &serde_json::to_vec_pretty(&m)?)?;
        Ok(())
    }
}
