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

const BROKEN: &str = "33333333-3333-3333-3333-333333333333";

fn set_mtime(p: &Path, secs: u64) {
    let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs);
    let f = std::fs::OpenOptions::new().write(true).open(p).unwrap();
    f.set_modified(t).unwrap();
}

#[test]
fn failed_session_is_logged_counted_and_does_not_stop_run() {
    let e = env();
    // A directory where the session file must go makes only that store write fail.
    std::fs::create_dir_all(e.home.join(format!("sessions/cc_{BROKEN}.jsonl"))).unwrap();
    let out = cmd(&e, &["pull", "--all"]).output().unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("written 2, unchanged 0, partial 0, skipped 2, missing 0"),
        "{stdout}"
    );
    let log = std::fs::read_to_string(e.home.join("logs/carryover.log")).expect("log missing");
    assert!(log.contains("pull_error"));
    assert!(log.contains(&format!("cc:{BROKEN}")));
    for word in ["diskutil", "Branch A", "Disk size"] {
        assert!(!log.contains(word), "log leaks {word}");
    }
}

fn dup_title(older_is_dup: bool) -> (String, String) {
    let e = env();
    let orig = e.root.join(format!("-Users-test-proj/{B}.jsonl"));
    let dup_dir = e.root.join("-Users-other");
    std::fs::create_dir_all(&dup_dir).unwrap();
    let dup = dup_dir.join(format!("{B}.jsonl"));
    let text = std::fs::read_to_string(&orig).unwrap();
    std::fs::write(&dup, text.replace("Disk check", "Dup title")).unwrap();
    let (o, d) = if older_is_dup {
        (2000, 1000)
    } else {
        (1000, 2000)
    };
    set_mtime(&orig, o);
    set_mtime(&dup, d);
    let out = cmd(&e, &["pull", "--all"]).output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let s = cmd(&e, &["search", "diskutil"]).output().unwrap();
    (stdout, String::from_utf8_lossy(&s.stdout).to_string())
}

#[test]
fn duplicate_source_id_keeps_newest_file() {
    let (out, search) = dup_title(true);
    assert!(
        out.contains("written 3, unchanged 0, partial 0, skipped 2"),
        "{out}"
    );
    assert!(search.contains("Disk check"), "{search}");
    let (out, search) = dup_title(false);
    assert!(
        out.contains("written 3, unchanged 0, partial 0, skipped 2"),
        "{out}"
    );
    assert!(search.contains("Dup title"), "{search}");
}

#[test]
fn pull_session_rejects_unsafe_id() {
    let e = env();
    cmd(&e, &["pull", "--session", "../x"])
        .assert()
        .code(1)
        .stderr("invalid session id\n");
}

#[test]
fn pull_session_picks_newest_of_duplicates() {
    let e = env();
    let orig = e.root.join(format!("-Users-test-proj/{B}.jsonl"));
    let dup_dir = e.root.join("-Users-other");
    std::fs::create_dir_all(&dup_dir).unwrap();
    let dup = dup_dir.join(format!("{B}.jsonl"));
    let text = std::fs::read_to_string(&orig).unwrap();
    std::fs::write(&dup, text.replace("Disk check", "Dup title")).unwrap();
    set_mtime(&orig, 1000);
    set_mtime(&dup, 2000);
    cmd(&e, &["pull", "--session", B]).assert().success();
    cmd(&e, &["search", "diskutil"])
        .assert()
        .stdout(predicate::str::contains("Dup title"));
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

#[test]
fn unreadable_source_file_is_skipped_not_fatal() {
    if !carryover_format::testutil::perms_enforced() {
        return; // root ignores 0o000
    }
    use std::os::unix::fs::PermissionsExt;
    let e = env();
    let bad = e.root.join(format!("-Users-test-proj/{B}.jsonl"));
    std::fs::set_permissions(&bad, std::fs::Permissions::from_mode(0o000)).unwrap();
    let out = cmd(&e, &["pull", "--all"]).output().unwrap();
    std::fs::set_permissions(&bad, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("written 2, unchanged 0, partial 0, skipped 2, missing 0"),
        "{stdout}"
    );
}

#[test]
fn missing_root_is_an_error_and_status_recovers() {
    let e = env();
    cmd(&e, &["pull", "--all"]).assert().success();
    let mut c = cmd(&e, &["pull", "--all"]);
    c.env("CARRYOVER_CLAUDE_ROOT", e.root.join("nope"));
    c.assert().failure();
    let list = std::fs::read_to_string(e.home.join("sessions.jsonl")).unwrap();
    assert!(!list.contains("source_missing"), "{list}");
    cmd(&e, &["pull", "--all"])
        .assert()
        .success()
        .stdout(predicate::str::contains("written 0, unchanged 3"));
    // a session marked missing returns to ok when its source comes back
    let f = e.root.join(format!("-Users-test-proj/{B}.jsonl"));
    let saved = std::fs::read(&f).unwrap();
    std::fs::remove_file(&f).unwrap();
    cmd(&e, &["pull", "--all"])
        .assert()
        .stdout(predicate::str::contains("missing 1"));
    std::fs::write(&f, saved).unwrap();
    cmd(&e, &["pull", "--all"]).assert().success();
    let list = std::fs::read_to_string(e.home.join("sessions.jsonl")).unwrap();
    assert!(!list.contains("source_missing"), "{list}");
}

#[test]
fn unreadable_file_is_not_marked_missing() {
    if !carryover_format::testutil::perms_enforced() {
        return; // root ignores 0o000
    }
    use std::os::unix::fs::PermissionsExt;
    let e = env();
    cmd(&e, &["pull", "--all"]).assert().success();
    let bad = e.root.join(format!("-Users-test-proj/{B}.jsonl"));
    std::fs::set_permissions(&bad, std::fs::Permissions::from_mode(0o000)).unwrap();
    let out = cmd(&e, &["pull", "--all"]).output().unwrap();
    std::fs::set_permissions(&bad, std::fs::Permissions::from_mode(0o644)).unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("missing 0"), "{stdout}");
}

/// Run with CARRYOVER_HOME set to another folder: the log must go to the
/// opened store, not to `Store::home()`.
#[test]
fn pull_logs_to_store_root() {
    let e = env();
    let store_root = e.home.join("other");
    let mut st = carryover_store::Store::open(&store_root).unwrap();
    // A folder where the session file must go makes the write fail.
    std::fs::create_dir_all(store_root.join(format!("sessions/cc_{B}.jsonl"))).unwrap();
    let a = carryover_adapters::ClaudeCode {
        root: e.root.clone(),
    };
    let r = carryover_cli::pull::pull_all(&mut st, &a).unwrap();
    assert!(r.skipped >= 1);
    let log = std::fs::read_to_string(store_root.join("logs/carryover.log")).unwrap();
    assert!(log.contains("pull_error"), "{log}");
}

#[test]
fn mcp_answers_on_stdio() {
    let e = env();
    cmd(&e, &["pull", "--all"]).assert().success();
    let input = concat!(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        "\n"
    );
    let out = cmd(&e, &["mcp"]).write_stdin(input).assert().success();
    let text = String::from_utf8(out.get_output().stdout.clone()).unwrap();
    let lines: Vec<serde_json::Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 2, "{text}");
    assert_eq!(lines[1]["result"]["tools"].as_array().unwrap().len(), 2);
}

#[test]
fn pack_checks_ids_before_starting() {
    let e = env();
    cmd(&e, &["pack", "cc:a", "cc:b", "cc:c", "cc:d", "--no-open"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("at most 3 sessions"));
    cmd(&e, &["pack", "cc:../x", "--no-open"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("not a session id"));
}

fn dead_url() -> String {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    format!("http://{}", l.local_addr().unwrap())
}

fn write_config(e: &Env, body: &str) {
    std::fs::create_dir_all(&e.home).unwrap();
    std::fs::write(e.home.join("config.toml"), body).unwrap();
}

fn pending_count(e: &Env) -> usize {
    carryover_store::Store::open(&e.home)
        .unwrap()
        .facts_pending()
        .unwrap()
        .len()
}

#[test]
fn facts_without_model_exits_2() {
    let e = env();
    cmd(&e, &["facts"])
        .assert()
        .code(2)
        .stdout(predicate::str::contains("No model set."));
}

#[test]
fn facts_refuses_cloud_model() {
    let e = env();
    cmd(&e, &["facts", "--model", "minimax-m3:cloud"])
        .assert()
        .code(2)
        .stdout(predicate::str::contains("is an Ollama cloud model"));
}

#[test]
fn facts_with_ollama_down_keeps_pending() {
    let e = env();
    cmd(&e, &["pull", "--all"]).assert().success();
    let before = pending_count(&e);
    assert!(before > 0);
    write_config(&e, &format!("[facts]\nurl = \"{}\"\n", dead_url()));
    cmd(&e, &["facts", "--model", "llama-test:3b"])
        .assert()
        .code(2)
        .stdout(predicate::str::contains("Facts stay pending"));
    assert_eq!(pending_count(&e), before);
}

#[test]
fn facts_quiet_always_exits_0() {
    let e = env();
    cmd(&e, &["facts", "--quiet"]).assert().success().stdout("");
}

#[test]
fn facts_end_to_end_with_fake_ollama() {
    use carryover_facts::testing::FakeOllama;
    let e = env();
    cmd(&e, &["pull", "--session", B]).assert().success();
    let fact = r#"{"facts":[{"text":"Prefers synthetic test data","kind":"preference","turn":"t1","supersedes":null}]}"#;
    let f = FakeOllama::start(vec![
        ("/api/version", 200, r#"{"version":"0.40.18"}"#.into()),
        ("/api/show", 200, r#"{"details":{}}"#.into()),
        ("/api/chat", 200, FakeOllama::chat_reply(fact)),
    ]);
    write_config(
        &e,
        &format!("[facts]\nurl = \"{}\"\nmodel = \"llama-test:3b\"\n", f.url),
    );
    cmd(&e, &["facts"])
        .env("OLLAMA_HOST", "http://192.168.1.5:11434")
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "facts: 1 done, 1 added, 0 superseded, 0 still pending",
        ));
    assert_eq!(f.requests.lock().unwrap().len(), 3);
    let lines = std::fs::read_to_string(e.home.join("facts.jsonl")).unwrap();
    assert_eq!(lines.lines().count(), 1);
    let log = std::fs::read_to_string(e.home.join("logs/carryover.log")).unwrap();
    assert!(log.contains("facts_run"), "{log}");
    assert!(!log.contains("synthetic test data"), "{log}");
}

#[test]
fn pulled_line_uses_store_id() {
    let e = env();
    let out = cmd(&e, &["pull", "--session", B]).assert().success();
    let line = String::from_utf8(out.get_output().stdout.clone()).unwrap();
    let st = carryover_store::Store::open(&e.home).unwrap();
    let id = st.list_sessions().unwrap()[0].id.clone();
    assert_eq!(line.trim(), format!("pulled {}", id.as_str()));
}

#[test]
fn pull_all_rewrites_index_once() {
    let e = env();
    let mut st = carryover_store::Store::open(&e.home).unwrap();
    let adapter = carryover_adapters::ClaudeCode {
        root: e.root.clone(),
    };
    let r = carryover_cli::pull::pull_all(&mut st, &adapter).unwrap();
    assert!(r.written > 1, "{r:?}");
    assert_eq!(st.index_writes(), 1);
}
