//! `carryover facts`: run pending sessions through local Ollama.

use crate::log::log_event;
use anyhow::{Result, anyhow};
use carryover_facts::{Config, LlmError, OllamaClient, RunError, RunReport, run_pending};
use carryover_format::SessionId;
use carryover_store::Upsert;
use std::path::Path;

/// Run facts for all pending sessions, or one. Logs counts only.
pub fn run_facts(home: &Path, session: Option<&str>, model: Option<&str>) -> Result<RunReport> {
    let res = run_inner(home, session, model);
    match &res {
        Ok(r) => {
            let n = |v: usize| v.to_string();
            log_event(
                home,
                "facts_run",
                &[
                    ("done", &n(r.done)),
                    ("added", &n(r.facts_added)),
                    ("superseded", &n(r.superseded)),
                    ("pending", &n(r.kept_pending)),
                    ("private", &n(r.skipped_private)),
                    ("bad_replies", &n(r.chunk_errors)),
                    ("ollama", r.ollama.unwrap_or("ok")),
                ],
            );
        }
        Err(e) => log_event(home, "facts_error", &[("kind", error_kind(e))]),
    }
    res
}

fn run_inner(home: &Path, session: Option<&str>, model: Option<&str>) -> Result<RunReport> {
    let mut cfg = Config::load(home)?;
    if let Some(m) = model {
        cfg.facts.model = Some(m.to_string());
    }
    let only = session
        .map(|s| SessionId::parse(s).map_err(|_| anyhow!("not a session id: {s}")))
        .transpose()?;
    let client = OllamaClient::new(&cfg.facts)?;
    Ok(run_pending(home, &client, &cfg.facts, only.as_ref())?)
}

pub fn error_kind(e: &anyhow::Error) -> &'static str {
    if let Some(l) = e.downcast_ref::<LlmError>() {
        l.kind()
    } else if let Some(r) = e.downcast_ref::<RunError>() {
        r.kind()
    } else {
        "other"
    }
}

/// The lines `carryover facts` prints for a finished run.
pub fn summary(r: &RunReport) -> String {
    let mut s = format!(
        "facts: {} done, {} added, {} superseded, {} still pending",
        r.done, r.facts_added, r.superseded, r.kept_pending
    );
    if r.skipped_private + r.chunk_errors + r.skipped_turns > 0 {
        s.push_str(&format!(
            "\nskipped: {} private, {} bad replies, {} old turns",
            r.skipped_private, r.chunk_errors, r.skipped_turns
        ));
    }
    s
}

/// The message and exit code for a failed run.
pub fn failure(e: &anyhow::Error) -> (String, i32) {
    match e.downcast_ref::<LlmError>() {
        Some(LlmError::NoModel) => (
            "No model set. Add [facts] model = \"<name>\" to ~/.carryover/config.toml or pass --model."
                .into(),
            2,
        ),
        Some(LlmError::CloudModel(m)) => (
            format!("Refused: {m} is an Ollama cloud model. It sends text off this Mac. Use a local model."),
            2,
        ),
        Some(l) => (l.to_string(), 2),
        None => match e.downcast_ref::<RunError>() {
            Some(RunError::Busy) => ("Another facts run is active.".into(), 0),
            _ => (e.to_string(), 1),
        },
    }
}

pub fn ollama_line(kind: &str) -> String {
    format!(
        "Ollama not ready ({kind}). Facts stay pending. Start Ollama and pull a local model, then run carryover facts again."
    )
}

/// The hook starts a background facts run only for a new or changed
/// session, and only with `facts.auto = true`.
pub fn should_spawn_facts(cfg: &Config, upsert: &Upsert) -> bool {
    cfg.facts.auto && *upsert == Upsert::Written
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spawn_only_on_written_with_auto() {
        let mut cfg = Config::default();
        assert!(!should_spawn_facts(&cfg, &Upsert::Written));
        cfg.facts.auto = true;
        assert!(should_spawn_facts(&cfg, &Upsert::Written));
        assert!(!should_spawn_facts(&cfg, &Upsert::Unchanged));
    }
}
