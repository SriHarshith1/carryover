//! Run pending sessions through the model and store the facts.

use crate::extract::extract_session;
use crate::{FactsConfig, LlmClient};
use carryover_format::SessionId;
use carryover_store::{Store, StoreError};
use std::fs::{OpenOptions, TryLockError};
use std::path::Path;

/// Counts only: safe to log.
#[derive(Debug, Default, Clone, PartialEq, serde::Serialize)]
pub struct RunReport {
    pub done: usize,
    pub kept_pending: usize,
    pub skipped_private: usize,
    pub facts_added: usize,
    pub superseded: usize,
    pub chunk_errors: usize,
    pub skipped_turns: usize,
    /// Pending sessions whose stored file could not be read.
    pub missing: usize,
    /// `LlmError::kind()` when the run stopped on Ollama.
    pub ollama: Option<&'static str>,
}

impl RunReport {
    /// The lines `carryover facts` and the UI show for a finished run.
    pub fn summary(&self) -> String {
        let mut s = format!(
            "facts: {} done, {} added, {} superseded, {} still pending",
            self.done, self.facts_added, self.superseded, self.kept_pending
        );
        if self.skipped_private + self.chunk_errors + self.skipped_turns > 0 {
            s.push_str(&format!(
                "\nskipped: {} private, {} bad replies, {} old turns",
                self.skipped_private, self.chunk_errors, self.skipped_turns
            ));
        }
        s
    }
}

#[derive(Debug, thiserror::Error)]
pub enum RunError {
    #[error("another facts run is active")]
    Busy,
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl RunError {
    pub fn kind(&self) -> &'static str {
        match self {
            RunError::Busy => "busy",
            RunError::Store(_) | RunError::Io(_) => "store",
        }
    }
}

/// The hook skips `facts.auto` when a run started this recently.
pub const AUTO_DEBOUNCE: std::time::Duration = std::time::Duration::from_secs(600);

/// A facts run started less than `d` ago (by the mtime of `<root>/facts.last`).
pub fn ran_within(root: &Path, d: std::time::Duration) -> bool {
    std::fs::metadata(root.join("facts.last"))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < d)
}

/// How many recent active facts from other sessions the model sees.
const KNOWN_GLOBAL: usize = 30;

/// Run all pending sessions (or only `only`, if it is pending). Holds
/// `<root>/facts.lock` for the whole run; never takes the store `.lock`.
pub fn run_pending(
    root: &Path,
    client: &dyn LlmClient,
    cfg: &FactsConfig,
    only: Option<&SessionId>,
) -> Result<RunReport, RunError> {
    let store = Store::open(root)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("facts.lock"))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Err(RunError::Busy),
        Err(TryLockError::Error(e)) => return Err(e.into()),
    }
    let mut targets = store.facts_pending()?;
    if let Some(o) = only {
        targets.retain(|t| t == o);
    }
    let mut r = RunReport::default();
    if targets.is_empty() {
        return Ok(r);
    }
    std::fs::write(root.join("facts.last"), jiff::Timestamp::now().to_string())?;
    // A failed rewrite after an earlier commit can leave facts.jsonl behind.
    store.sync_facts_file()?;
    if let Err(e) = client.check() {
        r.ollama = Some(e.kind());
        r.kept_pending = targets.len();
        return Ok(r);
    }
    for (i, id) in targets.iter().enumerate() {
        let (s, turns) = match store.session(id) {
            Ok(Some(x)) => x,
            Ok(None) => continue,
            // One unreadable session file must not stop the run.
            Err(StoreError::Io(_)) => {
                r.missing += 1;
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        if s.private {
            r.skipped_private += 1;
            continue;
        }
        let mut known = store.session_facts(id)?;
        for f in store.active_facts(KNOWN_GLOBAL)? {
            if !known.iter().any(|k| k.id == f.id) {
                known.push(f);
            }
        }
        let after = store.facts_last_turn(id)?;
        match extract_session(client, &s, &turns, &known, cfg, after.as_deref()) {
            Err(e) => {
                r.ollama = Some(e.kind());
                r.kept_pending += targets.len() - i;
                break;
            }
            Ok(x) => {
                r.chunk_errors += x.chunk_errors;
                r.skipped_turns += x.skipped_turns;
                let ap = store.apply_facts(id, &s.source_hash, &x.facts, x.last_turn.as_deref())?;
                r.facts_added += ap.inserted;
                r.superseded += ap.superseded;
                if ap.cleared {
                    r.done += 1;
                } else {
                    r.kept_pending += 1;
                }
            }
        }
    }
    Ok(r)
}
