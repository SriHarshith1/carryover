//! Claude Code Stop hook and its installer.
//!
//! The hook runs after every Claude Code session, so `run_stop` never panics out,
//! never prints, and the caller always exits 0.

use anyhow::{Result, anyhow, bail};
use carryover_adapters::{AdapterError, ClaudeCode, SourceAdapter, source_session};
use carryover_format::SessionId;
use carryover_store::{Store, StoreError};
use serde_json::{Value, json};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::log::log_event;
use crate::pull::{DeadlineExceeded, pull_one_by};

/// Whole-run budget. The caller allows 2 s; the other 0.5 s covers
/// process start, exit and a loaded machine.
const BUDGET: Duration = Duration::from_millis(1500);
const MAX_STDIN: u64 = 1 << 20;
const COMMAND_TAIL: &str = " hook stop";

/// The `hooks.Stop` group that runs `command`.
fn stop_group(command: &str) -> Value {
    json!({"hooks": [{"type": "command", "command": command, "timeout": 5}]})
}

/// True for `<exe> hook stop` where `<exe>` is named `carryover`, quoted or not.
fn is_our_command(c: &str) -> bool {
    let Some(prog) = c.trim().strip_suffix(COMMAND_TAIL) else {
        return false;
    };
    Path::new(prog.trim_matches('\''))
        .file_name()
        .is_some_and(|n| n == "carryover")
}

/// Single-quote `s` for a POSIX shell.
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Add the carryover Stop hook to `settings`. Keeps every other key and hook.
/// Adds nothing when a Stop hook command already runs `carryover hook stop`
/// (quoted or not).
pub fn merge_stop_hook(mut settings: Value, command: &str) -> Value {
    if !settings.is_object() {
        settings = json!({});
    }
    let obj = settings.as_object_mut().expect("object");
    let hooks = obj.entry("hooks").or_insert_with(|| json!({}));
    if !hooks.is_object() {
        *hooks = json!({});
    }
    let stop = hooks
        .as_object_mut()
        .expect("object")
        .entry("Stop")
        .or_insert_with(|| json!([]));
    if !stop.is_array() {
        *stop = json!([]);
    }
    let groups = stop.as_array_mut().expect("array");
    let present = groups.iter().any(|g| {
        g["hooks"].as_array().is_some_and(|hs| {
            hs.iter()
                .any(|h| h["command"].as_str().is_some_and(is_our_command))
        })
    });
    if !present {
        groups.push(stop_group(command));
    }
    settings
}

/// Session id for logs: only a plain id, never free text.
fn log_id(v: Option<&Value>) -> String {
    match v.and_then(Value::as_str) {
        Some(s)
            if (1..=64).contains(&s.len())
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') =>
        {
            s.to_string()
        }
        _ => "unknown".to_string(),
    }
}

fn fail(home: &Path, session: &str, kind: &str) {
    log_event(home, "hook_error", &[("session", session), ("kind", kind)]);
}

/// Handle one Stop event. Never fails and never prints.
pub fn run_stop() {
    let deadline = Instant::now() + BUDGET;
    // A panic must not print to stderr.
    std::panic::set_hook(Box::new(|_| {}));
    let caught = std::panic::catch_unwind(|| {
        #[cfg(debug_assertions)]
        if std::env::var_os("CARRYOVER_TEST_PANIC").is_some() {
            panic!("test panic");
        }
        let home = Store::home();
        let mut raw = Vec::new();
        let read = std::io::stdin().take(MAX_STDIN).read_to_end(&mut raw);
        let input: Option<Value> = read.ok().and_then(|_| serde_json::from_slice(&raw).ok());
        let Some(input) = input else {
            return fail(&home, "unknown", "bad_stdin");
        };
        let id = log_id(input.get("session_id"));
        let Some(tp) = input.get("transcript_path").and_then(Value::as_str) else {
            return fail(&home, &id, "bad_stdin");
        };
        if let Err(kind) = stop_inner(&home, Path::new(tp), deadline) {
            fail(&home, &id, kind);
        }
    });
    if caught.is_err() {
        fail(&Store::home(), "unknown", "hook_panic");
    }
}

fn stop_inner(
    home: &Path,
    transcript: &Path,
    deadline: Instant,
) -> std::result::Result<(), &'static str> {
    let adapter = ClaudeCode::from_env();
    let root = adapter.root.canonicalize().map_err(|_| "read")?;
    let path = transcript.canonicalize().map_err(|_| "read")?;
    if !path.starts_with(&root) {
        return Err("outside_root");
    }
    let s = match source_session(&path) {
        Ok(Some(s)) => s,
        Ok(None) => return Err("unsafe_name"),
        Err(_) => return Err("read"),
    };
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err("deadline");
    }
    let mut store = Store::open_with_busy(home, left)
        .map_err(|e| match e {
            StoreError::LockTimeout => "lock_timeout",
            _ => "store",
        })?
        .with_deadline(deadline);
    let up = pull_one_by(&mut store, &adapter, &s, deadline).map_err(|e| {
        if e.downcast_ref::<DeadlineExceeded>().is_some() {
            "deadline"
        } else if let Some(se) = e.downcast_ref::<StoreError>() {
            if matches!(se, StoreError::LockTimeout) {
                "lock_timeout"
            } else {
                "store"
            }
        } else if e.downcast_ref::<AdapterError>().is_some() {
            "read"
        } else {
            "other"
        }
    })?;
    drop(store);
    let cfg = carryover_facts::Config::load(home);
    if cfg.is_err() {
        log_event(home, "facts_config_invalid", &[]);
    }
    let auto = cfg.is_ok_and(|cfg| crate::facts::should_spawn_facts(&cfg, &up))
        && !carryover_facts::run::ran_within(home, carryover_facts::run::AUTO_DEBOUNCE);
    if auto {
        let id = SessionId::new(adapter.prefix(), &s.source_id);
        spawn_facts(home, id.as_str());
    }
    Ok(())
}

/// Start `carryover facts --session <id> --quiet` in the background. The hook
/// does not wait for it.
fn spawn_facts(home: &Path, id: &str) {
    use std::process::{Command, Stdio};
    let spawned = std::env::current_exe().and_then(|exe| {
        Command::new(exe)
            .args(["facts", "--session", id, "--quiet"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    });
    if spawned.is_err() {
        crate::log::log_event(home, "facts_spawn_failed", &[("session", id)]);
    }
}

fn settings_path() -> PathBuf {
    if let Some(p) = std::env::var_os("CARRYOVER_CLAUDE_SETTINGS") {
        return PathBuf::from(p);
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    home.join(".claude").join("settings.json")
}

fn hook_command() -> Result<String> {
    let exe = std::env::current_exe()?.canonicalize()?;
    Ok(format!(
        "{}{COMMAND_TAIL}",
        shell_quote(&exe.to_string_lossy())
    ))
}

fn shape_ok(v: &Value) -> bool {
    let Some(o) = v.as_object() else { return false };
    match o.get("hooks") {
        None => true,
        Some(h) => match h.as_object() {
            None => false,
            Some(h) => h.get("Stop").is_none_or(Value::is_array),
        },
    }
}

/// `carryover hook install [--write]`. Returns the text to print.
pub fn install(write: bool) -> Result<String> {
    let command = hook_command()?;
    if !write {
        let snippet = json!({"hooks": {"Stop": [stop_group(&command)]}});
        return Ok(serde_json::to_string_pretty(&snippet)?);
    }
    let mut path = settings_path();
    // A link to nothing: writing would replace the link with a plain file.
    if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) && !path.exists()
    {
        bail!("settings path is a broken symlink: {}", path.display());
    }
    // Follow a symlink so the link stays a link and the real file is replaced.
    if let Ok(real) = path.canonicalize() {
        path = real;
    }
    let original = match std::fs::read(&path) {
        Ok(b) => Some(b),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let current: Value = match &original {
        Some(b) => serde_json::from_slice(b)
            .map_err(|_| anyhow!("settings.json is not valid JSON; nothing written"))?,
        None => json!({}),
    };
    if !shape_ok(&current) {
        bail!("settings.json has an unexpected shape; nothing written");
    }
    let merged = merge_stop_hook(current.clone(), &command);
    if original.is_some() && merged == current {
        return Ok(format!("Stop hook already installed in {}", path.display()));
    }
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    if let Some(bytes) = &original {
        let mut name = path.file_name().unwrap_or_default().to_os_string();
        name.push(".carryover-backup");
        let backup = path.with_file_name(name);
        // Keep the first original: never overwrite an existing backup.
        if !backup.exists() {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            // Private from the first byte, then the same mode as the original.
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&backup)?;
            f.write_all(bytes)?;
            f.sync_all()?;
            std::fs::set_permissions(&backup, std::fs::metadata(&path)?.permissions())?;
        }
    }
    let mut body = serde_json::to_vec_pretty(&merged)?;
    body.push(b'\n');
    let tmp = tempfile::NamedTempFile::new_in(dir)?;
    std::fs::write(tmp.path(), &body)?;
    std::fs::File::open(tmp.path())?.sync_all()?;
    if let Some(Ok(meta)) = original.as_ref().map(|_| std::fs::metadata(&path)) {
        let _ = std::fs::set_permissions(tmp.path(), meta.permissions());
    }
    tmp.persist(&path).map_err(|e| e.error)?;
    Ok(format!("installed Stop hook in {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::shell_quote;

    #[test]
    fn shell_quote_handles_apostrophe() {
        assert_eq!(
            shell_quote("/Users/o'neil/bin/carryover"),
            "'/Users/o'\\''neil/bin/carryover'"
        );
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(format!("printf %s {}", shell_quote("/a b/o'neil")))
            .output()
            .unwrap();
        assert_eq!(String::from_utf8(out.stdout).unwrap(), "/a b/o'neil");
    }
}
