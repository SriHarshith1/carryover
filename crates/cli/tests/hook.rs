use assert_cmd::Command;
use carryover_cli::hook::merge_stop_hook;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const B: &str = "11111111-1111-1111-1111-111111111111";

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
    settings: PathBuf,
}

fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let root = tmp.path().join("claude");
    let settings = tmp.path().join("dotclaude").join("settings.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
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
        settings,
    }
}

fn cmd(e: &Env, args: &[&str]) -> Command {
    let mut c = Command::cargo_bin("carryover").unwrap();
    c.env("CARRYOVER_HOME", &e.home)
        .env("CARRYOVER_CLAUDE_ROOT", &e.root)
        .env("CARRYOVER_CLAUDE_SETTINGS", &e.settings)
        .args(args);
    c
}

fn transcript(e: &Env) -> PathBuf {
    e.root.join("-Users-test-proj").join(format!("{B}.jsonl"))
}

fn log(e: &Env) -> String {
    std::fs::read_to_string(e.home.join("logs/carryover.log")).unwrap_or_default()
}

fn stop(e: &Env, stdin: &str) -> assert_cmd::assert::Assert {
    cmd(e, &["hook", "stop"])
        .write_stdin(stdin.to_string())
        .assert()
        .success()
        .stdout("")
}

#[test]
fn hook_stop_pulls_the_session() {
    let e = env();
    let input = json!({"session_id": B, "transcript_path": transcript(&e), "cwd": "/x"});
    stop(&e, &input.to_string());
    assert!(e.home.join(format!("sessions/cc_{B}.jsonl")).is_file());
    assert!(!log(&e).contains("hook_error"));
}

#[test]
fn hook_stop_exits_zero_on_bad_stdin() {
    let e = env();
    stop(&e, "not json");
    let l = log(&e);
    assert!(l.contains("hook_error") && l.contains("bad_stdin"), "{l}");
}

#[test]
fn hook_stop_exits_zero_with_broken_store() {
    let e = env();
    std::fs::write(&e.home, "i am a file").unwrap();
    let input = json!({"session_id": B, "transcript_path": transcript(&e)});
    stop(&e, &input.to_string());
    assert!(e.home.is_file());
}

#[test]
fn hook_stop_rejects_path_outside_claude_root() {
    let e = env();
    let input = json!({"session_id": B, "transcript_path": "/etc/passwd"});
    stop(&e, &input.to_string());
    let l = log(&e);
    assert!(l.contains("outside_root"), "{l}");
    assert!(
        !e.home
            .join("sessions")
            .join(format!("cc_{B}.jsonl"))
            .exists()
    );
}

#[test]
fn hook_stop_rejects_dotdot_escape() {
    let e = env();
    let p = format!(
        "{}/-Users-test-proj/{}etc/passwd",
        e.root.display(),
        "../".repeat(40)
    );
    let input = json!({"session_id": B, "transcript_path": p});
    stop(&e, &input.to_string());
    assert!(log(&e).contains("outside_root"));
}

#[test]
fn hook_stop_logs_unsafe_name() {
    let e = env();
    let p = e.root.join("-Users-test-proj").join("not a uuid.jsonl");
    let input = json!({"session_id": "x", "transcript_path": p});
    stop(&e, &input.to_string());
    assert!(log(&e).contains("unsafe_name"));
}

#[test]
fn hook_stop_finishes_within_two_seconds() {
    let e = env();
    std::fs::create_dir_all(&e.home).unwrap();
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(e.home.join(".lock"))
        .unwrap();
    f.lock().unwrap();
    // A large transcript, so read and clean use part of the budget.
    let big = e.root.join("-Users-test-proj").join(format!("{B}.jsonl"));
    let mut body = String::new();
    for i in 0..8_000 {
        let t = if i % 2 == 0 { "user" } else { "assistant" };
        let parent = if i == 0 {
            "null".to_string()
        } else {
            format!("\"u{}\"", i - 1)
        };
        let text = "lorem ipsum dolor sit amet ".repeat(12);
        body.push_str(&format!("{{\"type\":\"{t}\",\"uuid\":\"u{i}\",\"parentUuid\":{parent},\"timestamp\":\"2026-01-01T10:00:00.000Z\",\"message\":{{\"role\":\"{t}\",\"content\":\"{text}\"}}}}\n"));
    }
    std::fs::write(&big, body).unwrap();
    // Warm up: the first run of a fresh binary is slow on some systems.
    stop(&e, "{}");
    let input = json!({"session_id": B, "transcript_path": transcript(&e)});
    let t = Instant::now();
    stop(&e, &input.to_string());
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    let l = log(&e);
    assert!(l.contains("lock_timeout") || l.contains("deadline"), "{l}");
    drop(f);
}

fn stop_cmds(v: &Value) -> Vec<String> {
    v["hooks"]["Stop"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|g| g["hooks"].as_array().unwrap().clone())
        .map(|h| h["command"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn merge_keeps_existing_stop_hooks() {
    let s = json!({
        "model": "x",
        "hooks": {
            "Stop": [{"hooks": [{"type": "command", "command": "log-activity.sh"}]}],
            "PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "guard.sh"}]}]
        }
    });
    let m = merge_stop_hook(s, "/bin/carryover hook stop");
    assert_eq!(m["model"], "x");
    assert_eq!(
        m["hooks"]["PreToolUse"][0]["hooks"][0]["command"],
        "guard.sh"
    );
    let c = stop_cmds(&m);
    assert_eq!(c, vec!["log-activity.sh", "/bin/carryover hook stop"]);
    assert_eq!(m["hooks"]["Stop"][1]["hooks"][0]["timeout"], 5);
    assert_eq!(m["hooks"]["Stop"][1]["hooks"][0]["type"], "command");
}

#[test]
fn merge_into_empty_object() {
    let m = merge_stop_hook(json!({}), "/b/carryover hook stop");
    assert_eq!(stop_cmds(&m), vec!["/b/carryover hook stop"]);
}

#[test]
fn merge_is_idempotent() {
    let once = merge_stop_hook(json!({"a": 1}), "/b/carryover hook stop");
    let twice = merge_stop_hook(once.clone(), "/b/carryover hook stop");
    assert_eq!(once, twice);
    let moved = merge_stop_hook(once.clone(), "/other/carryover hook stop");
    assert_eq!(once, moved);
}

#[test]
fn install_refuses_invalid_json() {
    let e = env();
    std::fs::write(&e.settings, "{ not json").unwrap();
    cmd(&e, &["hook", "install", "--write"])
        .assert()
        .code(1)
        .stderr("settings.json is not valid JSON; nothing written\n");
    assert_eq!(std::fs::read_to_string(&e.settings).unwrap(), "{ not json");
    assert!(
        !e.settings
            .with_file_name("settings.json.carryover-backup")
            .exists()
    );
}

#[test]
fn install_without_write_changes_nothing() {
    let e = env();
    let orig = r#"{"model":"x"}"#;
    std::fs::write(&e.settings, orig).unwrap();
    let out = cmd(&e, &["hook", "install"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: Value = serde_json::from_slice(&out).unwrap();
    let c = stop_cmds(&v);
    assert_eq!(c.len(), 1);
    assert!(
        c[0].starts_with('\'') && c[0].ends_with("carryover' hook stop"),
        "{c:?}"
    );
    assert!(v.get("model").is_none());
    assert_eq!(std::fs::read_to_string(&e.settings).unwrap(), orig);
    assert!(
        !e.settings
            .with_file_name("settings.json.carryover-backup")
            .exists()
    );
}

#[test]
fn install_write_backs_up_and_merges() {
    let e = env();
    let orig =
        r#"{"model":"x","hooks":{"Stop":[{"hooks":[{"type":"command","command":"a.sh"}]}]}}"#;
    std::fs::write(&e.settings, orig).unwrap();
    cmd(&e, &["hook", "install", "--write"])
        .assert()
        .success()
        .stdout(predicates::str::starts_with("installed Stop hook in "));
    let bak = e.settings.with_file_name("settings.json.carryover-backup");
    assert_eq!(std::fs::read_to_string(&bak).unwrap(), orig);
    let v: Value = serde_json::from_slice(&std::fs::read(&e.settings).unwrap()).unwrap();
    assert_eq!(v["model"], "x");
    let c = stop_cmds(&v);
    assert_eq!(c.len(), 2);
    assert_eq!(c[0], "a.sh");
    // second run adds nothing and keeps the first original in the backup
    cmd(&e, &["hook", "install", "--write"])
        .assert()
        .success()
        .stdout(predicates::str::starts_with(
            "Stop hook already installed in ",
        ));
    assert_eq!(std::fs::read_to_string(&bak).unwrap(), orig);
    let v2: Value = serde_json::from_slice(&std::fs::read(&e.settings).unwrap()).unwrap();
    assert_eq!(v, v2);
}

#[test]
fn install_write_creates_missing_file_without_backup() {
    let e = env();
    cmd(&e, &["hook", "install", "--write"]).assert().success();
    assert!(e.settings.is_file());
    assert!(
        !e.settings
            .with_file_name("settings.json.carryover-backup")
            .exists()
    );
}

#[test]
fn install_write_keeps_key_order() {
    let e = env();
    std::fs::write(&e.settings, r#"{"zeta":1,"alpha":{"yy":1,"aa":2},"mid":3}"#).unwrap();
    cmd(&e, &["hook", "install", "--write"]).assert().success();
    let text = std::fs::read_to_string(&e.settings).unwrap();
    let pos = |k: &str| text.find(k).unwrap();
    assert!(pos("\"zeta\"") < pos("\"alpha\""));
    assert!(pos("\"alpha\"") < pos("\"mid\""));
    assert!(pos("\"yy\"") < pos("\"aa\""));
}

#[test]
fn install_write_never_overwrites_existing_backup() {
    let e = env();
    let bak = e.settings.with_file_name("settings.json.carryover-backup");
    std::fs::write(&bak, "first original").unwrap();
    std::fs::write(&e.settings, r#"{"model":"x"}"#).unwrap();
    cmd(&e, &["hook", "install", "--write"]).assert().success();
    assert_eq!(std::fs::read_to_string(&bak).unwrap(), "first original");
}

#[cfg(unix)]
#[test]
fn install_write_follows_symlink() {
    let e = env();
    let real_dir = e.settings.parent().unwrap().join("real");
    std::fs::create_dir_all(&real_dir).unwrap();
    let real = real_dir.join("settings.json");
    std::fs::write(&real, r#"{"model":"x"}"#).unwrap();
    std::os::unix::fs::symlink(&real, &e.settings).unwrap();
    cmd(&e, &["hook", "install", "--write"]).assert().success();
    assert!(
        std::fs::symlink_metadata(&e.settings)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    let v: Value = serde_json::from_slice(&std::fs::read(&real).unwrap()).unwrap();
    assert_eq!(v["model"], "x");
    assert_eq!(stop_cmds(&v).len(), 1);
    assert!(real_dir.join("settings.json.carryover-backup").is_file());
}

#[test]
fn install_from_path_with_space_quotes_command_and_is_idempotent() {
    let e = env();
    let dir = e._tmp.path().join("a b");
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("carryover");
    std::fs::copy(assert_cmd::cargo::cargo_bin("carryover"), &exe).unwrap();
    let run = || {
        std::process::Command::new(&exe)
            .args(["hook", "install", "--write"])
            .env("CARRYOVER_CLAUDE_SETTINGS", &e.settings)
            .output()
            .unwrap()
    };
    assert!(run().status.success());
    assert!(run().status.success());
    let v: Value = serde_json::from_slice(&std::fs::read(&e.settings).unwrap()).unwrap();
    let c = stop_cmds(&v);
    assert_eq!(c.len(), 1, "{c:?}");
    let real = exe.canonicalize().unwrap();
    assert_eq!(c[0], format!("'{}' hook stop", real.display()));
}

#[test]
fn merge_recognises_old_unquoted_and_new_quoted_entries() {
    let old = merge_stop_hook(json!({}), "/x y/carryover hook stop");
    let again = merge_stop_hook(old.clone(), "'/x y/carryover' hook stop");
    assert_eq!(old, again);
    let quoted = merge_stop_hook(json!({}), "'/x y/carryover' hook stop");
    let again = merge_stop_hook(quoted.clone(), "/x y/carryover hook stop");
    assert_eq!(quoted, again);
    let other = merge_stop_hook(json!({}), "'/x y/other-tool' hook stop");
    assert_eq!(
        stop_cmds(&merge_stop_hook(other, "'/b/carryover' hook stop")).len(),
        2
    );
}

#[test]
fn clap_error_in_hook_stop_exits_zero() {
    let e = env();
    cmd(&e, &["hook", "stop", "--bogus-flag"])
        .assert()
        .code(0)
        .stdout("");
    cmd(&e, &["bogus-subcommand"]).assert().code(1);
}

#[test]
fn backup_keeps_the_settings_file_mode() {
    use std::os::unix::fs::PermissionsExt;
    let e = env();
    std::fs::write(&e.settings, r#"{"env":{"K":"v"}}"#).unwrap();
    std::fs::set_permissions(&e.settings, std::fs::Permissions::from_mode(0o600)).unwrap();
    cmd(&e, &["hook", "install", "--write"]).assert().success();
    let bak = e.settings.with_file_name("settings.json.carryover-backup");
    let mode = std::fs::metadata(&bak).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
}

#[test]
fn hook_with_auto_still_exits_fast() {
    use std::os::unix::fs::PermissionsExt;
    let e = env();
    std::fs::create_dir_all(&e.home).unwrap();
    std::fs::set_permissions(&e.home, std::fs::Permissions::from_mode(0o700)).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    std::fs::write(
        e.home.join("config.toml"),
        format!(
            "[facts]\nauto = true\nmodel = \"llama-test:3b\"\nurl = \"http://127.0.0.1:{port}\"\n"
        ),
    )
    .unwrap();
    let input = json!({"session_id": B, "transcript_path": transcript(&e)});
    let t = Instant::now();
    stop(&e, &input.to_string());
    assert!(t.elapsed() < Duration::from_secs(2));
    assert!(e.home.join(format!("sessions/cc_{B}.jsonl")).is_file());
    // The background facts run starts, finds Ollama down, and logs it.
    let until = Instant::now() + Duration::from_secs(10);
    while !log(&e).contains("facts_run") && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    let l = log(&e);
    assert!(l.contains("facts_run") && l.contains("unreachable"), "{l}");
}

#[test]
fn hook_auto_is_debounced_after_a_recent_run() {
    use std::os::unix::fs::PermissionsExt;
    let e = env();
    std::fs::create_dir_all(&e.home).unwrap();
    std::fs::set_permissions(&e.home, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(
        e.home.join("config.toml"),
        "[facts]\nauto = true\nmodel = \"llama-test:3b\"\nurl = \"http://127.0.0.1:9\"\n",
    )
    .unwrap();
    std::fs::write(e.home.join("facts.last"), "recent").unwrap();
    let input = json!({"session_id": B, "transcript_path": transcript(&e)});
    stop(&e, &input.to_string());
    std::thread::sleep(Duration::from_millis(1500));
    assert!(!log(&e).contains("facts_run"), "{}", log(&e));
}

#[test]
fn install_refuses_dangling_symlink() {
    let e = env();
    let _ = std::fs::remove_file(&e.settings);
    std::os::unix::fs::symlink(e.settings.with_file_name("missing.json"), &e.settings).unwrap();
    cmd(&e, &["hook", "install", "--write"])
        .assert()
        .code(1)
        .stderr(predicates::str::contains("broken symlink"));
    assert!(
        std::fs::symlink_metadata(&e.settings)
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

#[test]
fn hook_logs_invalid_config() {
    let e = env();
    std::fs::create_dir_all(&e.home).unwrap();
    std::fs::write(e.home.join("config.toml"), "[facts\nauto = yes").unwrap();
    let input = json!({"session_id": B, "transcript_path": transcript(&e)});
    stop(&e, &input.to_string());
    assert!(log(&e).contains("facts_config_invalid"), "{}", log(&e));
}

#[test]
fn hook_panic_exits_zero() {
    let e = env();
    let mut c = Command::cargo_bin("carryover").unwrap();
    c.env("CARRYOVER_HOME", &e.home)
        .env("CARRYOVER_CLAUDE_ROOT", &e.root)
        .env("CARRYOVER_TEST_PANIC", "1")
        .args(["hook", "stop"])
        .write_stdin("{}");
    c.assert().success().stderr("");
    assert!(log(&e).contains("hook_panic"), "{}", log(&e));
}
