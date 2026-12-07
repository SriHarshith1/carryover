use anyhow::Result;
use carryover_adapters::{ClaudeCode, SourceAdapter, SourceSession};
use carryover_clean::{Redactor, clean};
use carryover_format::{SessionId, SessionStatus};
use carryover_store::{Store, Upsert};
use std::collections::HashMap;
use std::time::Instant;

use crate::log::log_event;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PullReport {
    pub written: u32,
    pub unchanged: u32,
    pub partial: u32,
    pub skipped: u32,
    pub missing: u32,
}

/// The time budget ran out after read and clean, before the store write.
#[derive(Debug)]
pub struct DeadlineExceeded;

impl std::fmt::Display for DeadlineExceeded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("deadline exceeded")
    }
}

impl std::error::Error for DeadlineExceeded {}

/// Read, clean and store one source session. Returns the stored ID.
pub fn pull_one(
    store: &mut Store,
    adapter: &ClaudeCode,
    s: &SourceSession,
) -> Result<(Upsert, SessionId)> {
    let (up, _, id) = pull_checked(store, adapter, s, None)?;
    Ok((up, id))
}

/// Like `pull_one`, but give up with `DeadlineExceeded` when `deadline` has
/// passed after read and clean.
pub fn pull_one_by(
    store: &mut Store,
    adapter: &ClaudeCode,
    s: &SourceSession,
    deadline: Instant,
) -> Result<Upsert> {
    let (up, _, _) = pull_checked(store, adapter, s, Some(deadline))?;
    Ok(up)
}

fn pull_checked(
    store: &mut Store,
    adapter: &ClaudeCode,
    s: &SourceSession,
    deadline: Option<Instant>,
) -> Result<(Upsert, bool, SessionId)> {
    let raw = adapter.read(s)?;
    let (session, turns) = clean(
        &raw,
        adapter.app(),
        adapter.prefix(),
        &s.hash,
        &Redactor::builtin(),
    );
    if deadline.is_some_and(|d| Instant::now() >= d) {
        return Err(DeadlineExceeded.into());
    }
    let partial = session.status == SessionStatus::Partial;
    let up = store.upsert_session(&session, &turns, carryover_clean::CLEAN_VERSION)?;
    Ok((up, partial, session.id))
}

/// Pull every discovered session. One failing session does not stop the run.
pub fn pull_all(store: &mut Store, adapter: &ClaudeCode) -> Result<PullReport> {
    // A source root that is gone must not mark every stored session missing.
    if !adapter.root.is_dir() {
        anyhow::bail!("source root not found: {}", adapter.root.display());
    }
    let disc = adapter.discover()?;
    let mut report = PullReport {
        skipped: disc.skipped,
        ..Default::default()
    };
    // R7: same source id in two folders: keep the most recently modified file.
    let mut best: HashMap<String, usize> = HashMap::new();
    let mtime = |s: &SourceSession| std::fs::metadata(&s.path).and_then(|m| m.modified()).ok();
    for (i, s) in disc.sessions.iter().enumerate() {
        match best.get(&s.source_id) {
            Some(&j) if mtime(&disc.sessions[j]) >= mtime(s) => report.skipped += 1,
            Some(_) => {
                report.skipped += 1;
                best.insert(s.source_id.clone(), i);
            }
            None => {
                best.insert(s.source_id.clone(), i);
            }
        }
    }
    // Unreadable files still exist at the source: they are present.
    store.defer_index(true)?;
    let mut present: Vec<SessionId> = disc
        .unreadable
        .iter()
        .map(|id| SessionId::new(adapter.prefix(), id))
        .collect();
    for (i, s) in disc.sessions.iter().enumerate() {
        if best.get(&s.source_id) != Some(&i) {
            continue;
        }
        present.push(SessionId::new(adapter.prefix(), &s.source_id));
        match pull_checked(store, adapter, s, None) {
            Ok((up, partial, _)) => {
                match up {
                    Upsert::Written => report.written += 1,
                    Upsert::Unchanged => report.unchanged += 1,
                }
                if partial {
                    report.partial += 1;
                }
            }
            Err(e) => {
                report.skipped += 1;
                let id = SessionId::new(adapter.prefix(), &s.source_id);
                log_event(
                    store.root(),
                    "pull_error",
                    &[("session", id.as_str()), ("kind", error_kind(&e))],
                );
            }
        }
    }
    store.defer_index(false)?;
    report.missing = store.mark_source_missing(&present, adapter.app())?;
    store.set_last_pull(
        adapter.app(),
        &adapter.root.to_string_lossy(),
        jiff::Timestamp::now(),
    )?;
    Ok(report)
}

fn error_kind(e: &anyhow::Error) -> &'static str {
    if e.downcast_ref::<carryover_adapters::AdapterError>()
        .is_some()
    {
        "adapter"
    } else if e.downcast_ref::<carryover_store::StoreError>().is_some() {
        "store"
    } else {
        "other"
    }
}
