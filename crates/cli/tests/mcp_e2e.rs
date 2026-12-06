//! Spec §9: MCP end to end over stdio. Request, approve through the UI API,
//! get the approved content.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use carryover_store::Store;
use carryover_ui::{AppState, router};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use tower::ServiceExt;

const APPROVED: &str = "cc:11111111-1111-1111-1111-111111111111";
const OTHERS: &[&str] = &[
    "22222222-2222-2222-2222-222222222222",
    "33333333-3333-3333-3333-333333333333",
];
const HOST: &str = "127.0.0.1:7000";
const TOKEN: &str = "tok-e2e";
const CSRF: &str = "csrf-e2e";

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

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_carryover"))
}

/// POST a form to the in-process UI. Returns status and body.
async fn post(state: &AppState, path: &str, form: &str) -> (StatusCode, String) {
    let req = Request::post(path)
        .header("host", HOST)
        .header("cookie", format!("carryover_auth={TOKEN}"))
        .header("origin", format!("http://{HOST}"))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Body::from(form.to_string()))
        .unwrap();
    let r = router(state.clone()).oneshot(req).await.unwrap();
    let status = r.status();
    let bytes = r.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8_lossy(&bytes).to_string())
}

fn hidden(body: &str, name: &str) -> String {
    let key = format!("name=\"{name}\" value=\"");
    let i = body.find(&key).expect("hidden field") + key.len();
    body[i..].split('"').next().unwrap().to_string()
}

#[tokio::test(flavor = "current_thread")]
async fn request_approve_fetch_over_stdio() {
    flow(false).await;
}

#[tokio::test(flavor = "current_thread")]
async fn get_approved_starts_with_facts() {
    flow(true).await;
}

const FACT: &str = "Prefers synthetic test data";

/// Run one session's facts through a fake Ollama (one fact citing t1).
fn add_fact(home: &Path, root: &Path) {
    use carryover_facts::testing::FakeOllama;
    let reply =
        json!({"facts": [{"text": FACT, "kind": "preference", "turn": "t1", "supersedes": null}]});
    let f = FakeOllama::start(vec![
        ("/api/version", 200, r#"{"version":"0.40.18"}"#.into()),
        ("/api/show", 200, r#"{"details":{}}"#.into()),
        ("/api/chat", 200, FakeOllama::chat_reply(&reply.to_string())),
    ]);
    std::fs::write(
        home.join("config.toml"),
        format!("[facts]\nurl = \"{}\"\n", f.url),
    )
    .unwrap();
    let out = Command::new(bin())
        .env("CARRYOVER_HOME", home)
        .env("CARRYOVER_CLAUDE_ROOT", root)
        .args(["facts", "--session", APPROVED, "--model", "llama-test:3b"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

async fn flow(with_facts: bool) {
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
    let pulled = Command::new(bin())
        .env("CARRYOVER_HOME", &home)
        .env("CARRYOVER_CLAUDE_ROOT", &root)
        .args(["pull", "--all"])
        .output()
        .unwrap();
    assert!(pulled.status.success());
    if with_facts {
        add_fact(&home, &root);
    }

    let mut child = Command::new(bin())
        .env("CARRYOVER_HOME", &home)
        .env("CARRYOVER_CLAUDE_ROOT", &root)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut all_out = String::new();
    let mut call = |msg: Value, answer: bool| -> Option<Value> {
        writeln!(stdin, "{msg}").unwrap();
        stdin.flush().unwrap();
        if !answer {
            return None;
        }
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        all_out.push_str(&line);
        Some(serde_json::from_str(&line).unwrap())
    };

    let init = call(
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
            "protocolVersion":"2025-06-18","capabilities":{},
            "clientInfo":{"name":"e2e","version":"1"}}}),
        true,
    )
    .unwrap();
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    call(
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        false,
    );
    let req = call(
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{
            "name":"request_context",
            "arguments":{"query":"disk","reason":"user asked about disk"}}}),
        true,
    )
    .unwrap();
    let text = req["result"]["content"][0]["text"].as_str().unwrap();
    let rid = text
        .strip_prefix("pending ")
        .and_then(|t| t.lines().next())
        .expect("pending line")
        .to_string();

    // Approve in-process through the UI API.
    let state = AppState::for_test(home.clone(), 7000, TOKEN, CSRF);
    let form = format!("csrf={CSRF}&sessions={}", APPROVED.replace(':', "%3A"));
    let (st, body) = post(&state, &format!("/requests/{rid}/preview"), &form).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    let seen = hidden(&body, "seen_hash");
    let (st, body) = post(
        &state,
        &format!("/requests/{rid}/approve"),
        &format!("{form}&seen_hash={seen}"),
    )
    .await;
    assert_eq!(st, StatusCode::SEE_OTHER, "{body}");
    let approved_text = Store::open(&home)
        .unwrap()
        .request_content(&rid)
        .unwrap()
        .expect("approved content");

    let got = call(
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{
            "name":"get_approved","arguments":{"request_id": rid}}}),
        true,
    )
    .unwrap();
    assert_eq!(got["result"]["isError"], json!(false), "{got}");
    let sent = got["result"]["content"][0]["text"].as_str().unwrap();
    assert_eq!(sent, approved_text, "sent text equals the approved preview");
    if with_facts {
        let facts_at = sent.find("## Facts").expect("facts section");
        let session_at = sent.find("## Session").expect("session section");
        assert!(facts_at < session_at, "facts come first");
        let (_, turns) = Store::open(&home)
            .unwrap()
            .session(&carryover_format::SessionId::parse(APPROVED).unwrap())
            .unwrap()
            .unwrap();
        let first = carryover_format::main_thread(&turns, None)
            .into_iter()
            .find(|t| {
                matches!(
                    t.role,
                    carryover_format::Role::User | carryover_format::Role::Assistant
                )
            })
            .unwrap()
            .id
            .clone();
        assert!(
            sent.contains(&format!("- {FACT} [{APPROVED}/{first}]")),
            "{sent}"
        );
    } else {
        assert!(!sent.contains("## Facts"));
    }
    let hex: String = Sha256::digest(sent.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(seen, format!("sha256:{hex}"));

    drop(call);
    drop(stdin);
    let status = child.wait().unwrap();
    assert!(status.success(), "exit 0 when stdin closes");
    let mut rest = String::new();
    std::io::Read::read_to_string(&mut stdout, &mut rest).unwrap();
    all_out.push_str(&rest);

    let log = Store::open(&home).unwrap().audit_log(50).unwrap();
    let sent_ev = log
        .iter()
        .find(|e| e.event == "sent" && e.request.as_deref() == Some(rid.as_str()))
        .expect("sent audit event");
    assert_eq!(sent_ev.detail, format!("sha256={hex} bytes={}", sent.len()));
    assert!(all_out.contains("11111111-1111-1111-1111-111111111111"));
    for other in OTHERS {
        assert!(!all_out.contains(other), "{other} leaked to MCP stdout");
    }
}
