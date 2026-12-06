#![forbid(unsafe_code)]

mod files;

use carryover_format::{
    FORMAT_VERSION, FormatError, Manifest, Session, SessionId, SessionStatus, SourceInfo, Turn,
    check_version,
};
use chrono::{DateTime, SecondsFormat, Utc};
use fd_lock::RwLock;
use rusqlite::{Connection, OptionalExtension, params};
use std::fs::{self, File, OpenOptions};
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
}

fn stamp(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Nanos, true)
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
        files::ensure_private_dir(root)?;
        let manifest_path = root.join("manifest.json");
        if manifest_path.exists() {
            let m: Manifest = serde_json::from_slice(&fs::read(&manifest_path)?)?;
            check_version(&m)?;
        } else {
            let m = Manifest {
                format_version: FORMAT_VERSION,
                created: Utc::now(),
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
        db.busy_timeout(Duration::from_millis(5000))?;
        db.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()))?;
        db.execute_batch(SCHEMA)?;
        Ok(Store {
            root: root.to_path_buf(),
            db,
            lock_timeout: None,
        })
    }

    /// Give up waiting for the store lock after `d` (default: wait without limit).
    pub fn with_lock_timeout(mut self, d: Duration) -> Store {
        self.lock_timeout = Some(d);
        self
    }

    fn lock_file(&self) -> Result<RwLock<File>, StoreError> {
        let f = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.root.join(".lock"))?;
        Ok(RwLock::new(f))
    }

    fn acquire<'a>(
        &self,
        lock: &'a mut RwLock<File>,
    ) -> Result<fd_lock::RwLockWriteGuard<'a, File>, StoreError> {
        let Some(limit) = self.lock_timeout else {
            return Ok(lock.write()?);
        };
        let start = Instant::now();
        // The borrow checker rejects returning a guard from inside a retry loop,
        // so poll with a probe first, then take the real guard.
        loop {
            match lock.try_write() {
                Ok(g) => {
                    drop(g);
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if start.elapsed() >= limit {
                        return Err(StoreError::LockTimeout);
                    }
                    std::thread::sleep(LOCK_POLL);
                }
                Err(e) => return Err(e.into()),
            }
        }
        // A lost race between the probe and this call counts as a timeout.
        lock.try_write().map_err(|e| match e.kind() {
            std::io::ErrorKind::WouldBlock => StoreError::LockTimeout,
            _ => e.into(),
        })
    }

    fn session_path(&self, id: &SessionId) -> PathBuf {
        self.root
            .join("sessions")
            .join(format!("{}.jsonl", id.file_stem()))
    }

    pub fn upsert_session(&mut self, s: &Session, turns: &[Turn]) -> Result<Upsert, StoreError> {
        let mut lock = self.lock_file()?;
        let _guard = self.acquire(&mut lock)?;
        let old: Option<String> = self
            .db
            .query_row(
                "SELECT source_hash FROM sessions WHERE id = ?1",
                [s.id.as_str()],
                |r| r.get(0),
            )
            .optional()?;
        if old.as_deref() == Some(s.source_hash.as_str()) {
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
            "INSERT OR REPLACE INTO sessions(id, json, source_hash, ended, facts_pending) \
             VALUES (?1, ?2, ?3, ?4, 1)",
            params![s.id.as_str(), json, s.source_hash, stamp(s.ended)],
        )?;
        tx.commit()?;
        self.rewrite_index()?;
        Ok(Upsert::Written)
    }

    fn rewrite_index(&self) -> Result<(), StoreError> {
        let mut out = String::new();
        for s in self.list_sessions()? {
            out.push_str(&serde_json::to_string(&s)?);
            out.push('\n');
        }
        files::atomic_write(&self.root.join("sessions.jsonl"), out.as_bytes())?;
        Ok(())
    }

    pub fn session(&self, id: &SessionId) -> Result<Option<(Session, Vec<Turn>)>, StoreError> {
        let json: Option<String> = self
            .db
            .query_row(
                "SELECT json FROM sessions WHERE id = ?1",
                [id.as_str()],
                |r| r.get(0),
            )
            .optional()?;
        let Some(json) = json else { return Ok(None) };
        let session: Session = serde_json::from_str(&json)?;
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
            .prepare("SELECT json FROM sessions ORDER BY ended DESC, id ASC")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(serde_json::from_str(&r?)?);
        }
        Ok(out)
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
        let mut lock = self.lock_file()?;
        let _guard = self.acquire(&mut lock)?;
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
            "SELECT id FROM sessions WHERE facts_pending = 1 ORDER BY ended DESC, id ASC",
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
        at: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let mut lock = self.lock_file()?;
        let _guard = self.acquire(&mut lock)?;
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
