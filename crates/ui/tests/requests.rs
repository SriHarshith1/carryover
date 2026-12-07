mod common;

use axum::http::StatusCode;
use carryover_clean::Redactor;
use carryover_format::{Request, RequestStatus, SessionId};
use carryover_gate::{Gate, PackOptions};
use common::*;
use jiff::Timestamp;

fn new_request(u: &Ui) -> String {
    let st = u.store();
    Gate::new(&st, Redactor::builtin())
        .request_context("gemini-cli", "zebra", "needs context")
        .unwrap()
}

/// The `seen_hash` hidden field on a preview page.
fn seen_hash(body: &str) -> String {
    let i = body
        .find("name=\"seen_hash\" value=\"")
        .expect("seen_hash field")
        + 24;
    body[i..].split('"').next().unwrap().to_string()
}

#[tokio::test]
async fn queue_lists_pending_request() {
    let u = ui();
    let rid = new_request(&u);
    let r = get(&u, "/requests").await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains(&rid) && r.body.contains("gemini-cli"));
    let d = get(&u, &format!("/requests/{rid}")).await;
    assert_eq!(d.status, StatusCode::OK);
    assert!(d.body.contains("needs context") && d.body.contains("cc:aaa"));
}

#[tokio::test]
async fn preview_then_approve_stores_exact_text() {
    let u = ui();
    let rid = new_request(&u);
    let form = format!("csrf={CSRF}&sessions=cc%3Aaaa+cc%3Abbb");
    let p = post(&u, &format!("/requests/{rid}/preview"), &form).await;
    assert_eq!(p.status, StatusCode::OK);
    assert!(p.body.contains("&lt;script&gt;"), "preview is escaped");
    let hash = seen_hash(&p.body);
    let a = post(
        &u,
        &format!("/requests/{rid}/approve"),
        &format!("{form}&seen_hash={hash}"),
    )
    .await;
    assert_eq!(a.status, StatusCode::SEE_OTHER, "{}", a.body);
    let st = u.store();
    let want = Gate::new(&st, Redactor::builtin())
        .preview(
            &[SessionId::new("cc", "aaa"), SessionId::new("cc", "bbb")],
            PackOptions::default(),
        )
        .unwrap();
    assert_eq!(want.hash, hash);
    assert_eq!(
        st.request_content(&rid).unwrap().as_deref(),
        Some(want.text.as_str())
    );
}

#[tokio::test]
async fn approve_refuses_changed_preview() {
    let u = ui();
    let rid = new_request(&u);
    let form = format!("csrf={CSRF}&sessions=cc%3Aaaa");
    let hash = seen_hash(
        &post(&u, &format!("/requests/{rid}/preview"), &form)
            .await
            .body,
    );
    let (s, t) = session("aaa", "alpha talk", &["zebra one", "zebra two", "new turn"]);
    u.store().upsert_session(&s, &t, 2).unwrap();
    let a = post(
        &u,
        &format!("/requests/{rid}/approve"),
        &format!("{form}&seen_hash={hash}"),
    )
    .await;
    assert!(
        a.body
            .contains("The sessions changed after the preview. Preview again."),
        "{}",
        a.body
    );
    let st = u.store();
    assert_eq!(
        st.request(&rid).unwrap().unwrap().status,
        RequestStatus::Pending
    );
    assert_eq!(st.request_content(&rid).unwrap(), None);
}

#[tokio::test]
async fn approve_four_sessions_is_refused() {
    let u = ui();
    let rid = new_request(&u);
    let r = post(
        &u,
        &format!("/requests/{rid}/preview"),
        &format!("csrf={CSRF}&sessions=cc%3Aaaa+cc%3Abbb+cc%3Accc+cc%3Addd"),
    )
    .await;
    assert!(
        r.body.contains("at most 3 sessions per export"),
        "{}",
        r.body
    );
    assert_eq!(
        u.store().request(&rid).unwrap().unwrap().status,
        RequestStatus::Pending
    );
}

#[tokio::test]
async fn approve_expired_shows_not_pending() {
    let u = ui();
    let st = u.store();
    st.insert_request(&Request {
        id: "r_old".into(),
        client: "t".into(),
        reason: "r".into(),
        query: "q".into(),
        sessions: vec![],
        status: RequestStatus::Pending,
        created: Timestamp::now() - jiff::SignedDuration::from_mins(11),
        decided: None,
        sent_hash: None,
    })
    .unwrap();
    let p = Gate::new(&st, Redactor::builtin())
        .preview(&[SessionId::new("cc", "aaa")], PackOptions::default())
        .unwrap();
    let a = post(
        &u,
        "/requests/r_old/approve",
        &format!("csrf={CSRF}&sessions=cc%3Aaaa&seen_hash={}", p.hash),
    )
    .await;
    assert!(
        a.body.contains("This request is no longer pending."),
        "{}",
        a.body
    );
}

#[tokio::test]
async fn block_sets_blocked() {
    let u = ui();
    let rid = new_request(&u);
    let r = post(
        &u,
        &format!("/requests/{rid}/block"),
        &format!("csrf={CSRF}"),
    )
    .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(
        u.store().request(&rid).unwrap().unwrap().status,
        RequestStatus::Blocked
    );
}

#[tokio::test]
async fn audit_page_lists_events() {
    let u = ui();
    let rid = new_request(&u);
    let r = get(&u, "/audit").await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("created") && r.body.contains(&rid));
}

#[tokio::test]
async fn facts_empty_state() {
    let u = ui();
    let r = get(&u, "/facts").await;
    assert!(
        r.body
            .contains("No facts yet. Run facts with a local Ollama model.")
    );
}

#[tokio::test]
async fn every_post_route_needs_csrf() {
    let u = ui();
    let rid = new_request(&u);
    for path in [
        "/sessions/cc:aaa/private".to_string(),
        format!("/requests/{rid}/preview"),
        format!("/requests/{rid}/approve"),
        format!("/requests/{rid}/block"),
        "/export/preview".to_string(),
        "/export/copy".to_string(),
    ] {
        let r = post(&u, &path, "sessions=cc%3Aaaa&private=1&seen_hash=x").await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{path}");
    }
    assert_eq!(
        u.store().request(&rid).unwrap().unwrap().status,
        RequestStatus::Pending
    );
}

#[tokio::test]
async fn prefill_drops_sessions_made_private() {
    let u = ui();
    let st = u.store();
    st.insert_request(&Request {
        id: "r_pf".into(),
        client: "codex".into(),
        reason: "r".into(),
        query: "q".into(),
        sessions: vec![SessionId::new("cc", "aaa"), SessionId::new("cc", "bbb")],
        status: RequestStatus::Pending,
        created: Timestamp::now(),
        decided: None,
        sent_hash: None,
    })
    .unwrap();
    st.set_private(&SessionId::new("cc", "bbb"), true).unwrap();
    let d = get(&u, "/requests/r_pf").await;
    assert_eq!(d.status, StatusCode::OK);
    assert!(d.body.contains("cc:aaa"), "{}", d.body);
    assert!(!d.body.contains("cc:bbb"), "{}", d.body);
}
