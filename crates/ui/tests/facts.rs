mod common;

use carryover_facts::testing::FakeOllama;
use common::*;
use std::time::{Duration, Instant};

fn config(u: &Ui, url: &str) {
    std::fs::write(
        u.state.home.join("config.toml"),
        format!("[facts]\nurl = \"{url}\"\nmodel = \"llama-test:3b\"\n"),
    )
    .unwrap();
}

fn dead_url() -> String {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    format!("http://{}", l.local_addr().unwrap())
}

/// GET /facts until the body contains `want` (max 5 s).
async fn wait_for(u: &Ui, want: &str) -> String {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let r = get(u, "/facts").await;
        if r.body.contains(want) || Instant::now() > until {
            return r.body;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn facts_page_shows_pending_count_and_button() {
    let u = ui();
    let r = get(&u, "/facts").await;
    assert!(
        r.body.contains("2 sessions waiting for facts."),
        "{}",
        r.body
    );
    assert!(r.body.contains("Run facts now"));
    assert!(r.body.contains("action=\"/facts/run\""));
    assert!(r.body.contains(&format!("name=\"csrf\" value=\"{CSRF}\"")));
}

#[tokio::test]
async fn run_without_csrf_is_403() {
    let u = ui();
    assert_eq!(post(&u, "/facts/run", "").await.status, 403);
    assert_eq!(post(&u, "/facts/run", "csrf=wrong").await.status, 403);
}

#[tokio::test]
async fn run_with_fake_ollama_adds_facts() {
    let u = ui();
    let reply = |t: &str| {
        FakeOllama::chat_reply(
            &serde_json::json!({"facts": [{"text": t, "kind": "project", "turn": "t1", "supersedes": null}]})
                .to_string(),
        )
    };
    let f = FakeOllama::start(vec![
        ("/api/version", 200, r#"{"version":"0.40.18"}"#.into()),
        ("/api/show", 200, r#"{"details":{}}"#.into()),
        ("/api/chat", 200, reply("Works on <alpha> & beta")),
        ("/api/chat", 200, reply("Likes zebras")),
    ]);
    config(&u, &f.url);
    let r = post(&u, "/facts/run", &format!("csrf={CSRF}")).await;
    assert_eq!(r.status, 303);
    let body = wait_for(&u, "facts: 2 done").await;
    assert!(body.contains("facts: 2 done, 2 added"), "{body}");
    assert!(body.contains("Works on &lt;alpha&gt; &amp; beta"), "{body}");
    assert!(body.contains("Likes zebras"));
    assert!(body.contains("0 sessions waiting for facts."));
}

#[tokio::test]
async fn run_with_ollama_down_shows_pending() {
    let u = ui();
    config(&u, &dead_url());
    let r = post(&u, "/facts/run", &format!("csrf={CSRF}")).await;
    assert_eq!(r.status, 303);
    let body = wait_for(&u, "Ollama not ready").await;
    assert!(
        body.contains("Ollama not ready (unreachable). Facts stay pending."),
        "{body}"
    );
    assert!(body.contains("2 sessions waiting for facts."));
}

#[tokio::test]
async fn run_without_model_says_so() {
    let u = ui();
    let r = post(&u, "/facts/run", &format!("csrf={CSRF}")).await;
    assert_eq!(r.status, 303);
    let body = wait_for(&u, "No model set").await;
    assert!(body.contains("No model set."), "{body}");
}

#[tokio::test]
async fn ui_facts_run_logged() {
    let u = ui();
    config(&u, &dead_url());
    post(&u, "/facts/run", &format!("csrf={CSRF}")).await;
    let path = u.state.home.join("logs/carryover.log");
    let until = Instant::now() + Duration::from_secs(5);
    let mut log = String::new();
    while Instant::now() < until {
        log = std::fs::read_to_string(&path).unwrap_or_default();
        if log.contains("facts_run") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(log.contains("\"facts_run\""), "{log}");
}

#[tokio::test]
async fn ui_500_is_logged_without_detail() {
    let u = ui();
    let sessions = u.state.home.join("sessions");
    std::fs::rename(&sessions, u.state.home.join("moved")).unwrap();
    std::fs::write(&sessions, "not a dir").unwrap();
    let r = get(&u, "/sessions").await;
    assert_eq!(r.status, axum::http::StatusCode::INTERNAL_SERVER_ERROR);
    let log = std::fs::read_to_string(u.state.home.join("logs/carryover.log")).unwrap_or_default();
    assert!(log.contains("\"ui_error\""), "{log}");
    assert!(!log.contains("zebra"), "{log}");
}
