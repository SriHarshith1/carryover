use assert_cmd::Command;
use predicates::prelude::*;
use std::path::{Path, PathBuf};

const B: &str = "11111111-1111-1111-1111-111111111111";
const BR: &str = "22222222-2222-2222-2222-222222222222";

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
    Env {
        _tmp: tmp,
        home,
        root,
    }
}

fn cmd(e: &Env, args: &[&str]) -> Command {
    let mut c = Command::cargo_bin("carryover").unwrap();
    c.env("CARRYOVER_HOME", &e.home)
        .env("CARRYOVER_CLAUDE_ROOT", &e.root)
        .args(args);
    c
}

#[test]
fn pull_all_reports_counts() {
    let e = env();
    cmd(&e, &["pull", "--all"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "written 3, unchanged 0, partial 0, skipped 1, missing 0",
        ));
}

#[test]
fn second_pull_is_unchanged() {
    let e = env();
    cmd(&e, &["pull", "--all"]).assert().success();
    cmd(&e, &["pull", "--all"])
        .assert()
        .success()
        .stdout(predicate::str::contains("written 0, unchanged 3"));
}

#[test]
fn pull_all_sets_last_pull() {
    let e = env();
    cmd(&e, &["pull", "--all"]).assert().success();
    let m: serde_json::Value =
        serde_json::from_slice(&std::fs::read(e.home.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(m["sources"][0]["app"], "claude-code");
    assert!(m["sources"][0]["last_pull"].is_string());
}

#[test]
fn deleted_source_is_missing_not_deleted() {
    let e = env();
    cmd(&e, &["pull", "--all"]).assert().success();
    std::fs::remove_file(e.root.join(format!("-Users-test-proj/{B}.jsonl"))).unwrap();
    cmd(&e, &["pull", "--all"])
        .assert()
        .success()
        .stdout(predicate::str::contains("missing 1"));
    cmd(&e, &["show", &format!("cc:{B}")]).assert().success();
}

#[test]
fn pull_one_session() {
    let e = env();
    cmd(&e, &["pull", "--session", B]).assert().success();
    let list = std::fs::read_to_string(e.home.join("sessions.jsonl")).unwrap();
    assert_eq!(list.lines().count(), 1);
    cmd(&e, &["pull", "--session", "nope"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("nope"));
}

#[test]
fn search_prints_session_and_snippet() {
    let e = env();
    cmd(&e, &["pull", "--all"]).assert().success();
    cmd(&e, &["search", "diskutil"])
        .assert()
        .success()
        .stdout(predicate::str::starts_with("cc:1111"));
}

#[test]
fn show_prints_main_thread_only() {
    let e = env();
    cmd(&e, &["pull", "--all"]).assert().success();
    let id = format!("cc:{BR}");
    cmd(&e, &["show", &id])
        .assert()
        .success()
        .stdout(predicate::str::contains("[assistant] Branch A"))
        .stdout(predicate::str::contains("Branch B").not());
    cmd(&e, &["show", &id, "--all-branches"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Branch B"));
    cmd(&e, &["show", &id, "--json"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\"role\":\"user\""));
}

#[test]
fn show_unknown_id_fails_cleanly() {
    let e = env();
    cmd(&e, &["show", "cc:nope"])
        .assert()
        .code(1)
        .stderr("no session cc:nope\n");
}

#[test]
fn log_has_no_session_text() {
    let e = env();
    cmd(&e, &["pull", "--all"]).assert().success();
    if let Ok(log) = std::fs::read_to_string(e.home.join("logs/carryover.log")) {
        assert!(!log.contains("diskutil"));
    }
}

#[test]
fn log_event_writes_json_line() {
    let tmp = tempfile::tempdir().unwrap();
    carryover_cli::log::log_event(tmp.path(), "x", &[("session", "cc:1")]);
    let s = std::fs::read_to_string(tmp.path().join("logs/carryover.log")).unwrap();
    let v: serde_json::Value = serde_json::from_str(s.trim()).unwrap();
    assert_eq!(v["event"], "x");
    assert_eq!(v["session"], "cc:1");
    assert!(v["ts"].is_string());
}
