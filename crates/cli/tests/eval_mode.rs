//! The `eval-mode` build feature: auto-approve exists only there.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_carryover"))
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let t = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &t);
        } else {
            std::fs::copy(e.path(), t).unwrap();
        }
    }
}

struct Env {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    root: PathBuf,
}

fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let root = tmp.path().join("claude");
    copy_dir(
        Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../adapters/tests/fixtures/claude_code"
        )),
        &root,
    );
    let out = Command::new(bin())
        .env("CARRYOVER_HOME", &home)
        .env("CARRYOVER_CLAUDE_ROOT", &root)
        .args(["pull", "--all"])
        .output()
        .unwrap();
    assert!(out.status.success());
    Env {
        _tmp: tmp,
        home,
        root,
    }
}

/// Request context then fetch it at once, with auto-approve asked for.
/// Returns the `get_approved` text.
fn request_then_fetch(e: &Env) -> String {
    let mut child = Command::new(bin())
        .env("CARRYOVER_HOME", &e.home)
        .env("CARRYOVER_CLAUDE_ROOT", &e.root)
        .env("CARRYOVER_EVAL_AUTO_APPROVE", "1")
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut ask = |msg: Value| -> Value {
        writeln!(stdin, "{msg}").unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        out.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    };
    ask(
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"evals","version":"1"}}}),
    );
    let r = ask(
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{
        "name":"request_context","arguments":{"query":"disk","reason":"eval"}}}),
    );
    let text = r["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_string();
    let rid = text
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .last()
        .unwrap()
        .to_string();
    let r = ask(
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{
        "name":"get_approved","arguments":{"request_id": rid}}}),
    );
    drop(stdin);
    let _ = child.wait();
    r["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_string()
}

#[cfg(not(feature = "eval-mode"))]
#[test]
fn auto_approve_env_ignored_without_feature() {
    let e = env();
    assert_eq!(request_then_fetch(&e), "pending");
}

#[cfg(feature = "eval-mode")]
#[test]
fn auto_approve_with_feature() {
    let e = env();
    let text = request_then_fetch(&e);
    assert!(text.starts_with("# Carryover context"), "{text}");
    let st = carryover_store::Store::open(&e.home).unwrap();
    let log = st.audit_log(10).unwrap();
    let events: Vec<&str> = log.iter().rev().map(|a| a.event.as_str()).collect();
    assert_eq!(events, ["created", "approved", "sent"], "{log:?}");
    let hash = |d: &str| {
        d.split_whitespace()
            .find_map(|kv| kv.strip_prefix("sha256="))
            .unwrap()
            .to_string()
    };
    assert_eq!(hash(&log[1].detail), hash(&log[0].detail));
}

#[cfg(feature = "eval-mode")]
#[test]
fn eval_build_refuses_hook_install() {
    let e = env();
    let out = Command::new(bin())
        .env("CARRYOVER_HOME", &e.home)
        .env("CARRYOVER_CLAUDE_SETTINGS", e.home.join("settings.json"))
        .args(["hook", "install", "--write"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("eval-mode build: not for daily use"));
    assert!(!e.home.join("settings.json").exists());
}

#[cfg(feature = "eval-mode")]
#[test]
fn eval_build_refuses_ui() {
    let e = env();
    let out = Command::new(bin())
        .env("CARRYOVER_HOME", &e.home)
        .args(["ui", "--no-open"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("eval-mode build: not for daily use"));
}

#[cfg(feature = "eval-mode")]
#[test]
fn version_marks_eval_build() {
    let out = Command::new(bin()).arg("--version").output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "carryover 0.1.0+eval-mode"
    );
}

#[cfg(feature = "eval-mode")]
#[test]
fn eval_build_hook_stop_exits_zero() {
    let e = env();
    let out = Command::new(bin())
        .env("CARRYOVER_HOME", &e.home)
        .args(["hook", "stop"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "exit 2 would block Claude Code");
    let log = std::fs::read_to_string(e.home.join("logs/carryover.log")).unwrap_or_default();
    assert!(log.contains("eval_build_refused"), "{log}");
}
