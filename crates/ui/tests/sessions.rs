mod common;

use axum::http::StatusCode;
use common::*;

#[tokio::test]
async fn session_list_shows_sessions() {
    let u = ui();
    let r = get(&u, "/sessions").await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("alpha talk") && r.body.contains("cc:aaa"));
    assert!(r.body.contains("&lt;b&gt;bold title&lt;/b&gt;"));
    assert!(r.body.contains("/static/style.css"));
}

#[tokio::test]
async fn session_text_is_escaped() {
    let u = ui();
    let r = get(&u, "/sessions/cc:bbb").await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(
        r.body.contains("&lt;script&gt;alert(1)&lt;/script&gt;"),
        "{}",
        r.body
    );
    assert!(!r.body.contains("<script>alert"));
    assert!(!r.body.contains("<img src=x"));
    assert!(!r.body.contains("<b>bold"));
}

#[tokio::test]
async fn search_groups_by_session() {
    let u = ui();
    let r = get(&u, "/sessions?q=zebra").await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(
        r.body.matches("class=\"hit-session\"").count(),
        1,
        "{}",
        r.body
    );
    assert!(r.body.matches("class=\"snippet\"").count() <= 3);
    let r = get(&u, "/sessions?q=%3Cscript%3E").await;
    assert!(!r.body.contains("<script>"));
}

#[tokio::test]
async fn private_toggle_round_trip() {
    let u = ui();
    let r = post(
        &u,
        "/sessions/cc:aaa/private",
        &format!("private=1&csrf={CSRF}"),
    )
    .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(r.headers["location"], "/sessions/cc:aaa");
    assert!(
        u.store()
            .session(&carryover_format::SessionId::new("cc", "aaa"))
            .unwrap()
            .unwrap()
            .0
            .private
    );
    let page = get(&u, "/sessions/cc:aaa").await;
    assert!(page.body.contains("private"));
    post(
        &u,
        "/sessions/cc:aaa/private",
        &format!("private=0&csrf={CSRF}"),
    )
    .await;
    assert!(
        !u.store()
            .session(&carryover_format::SessionId::new("cc", "aaa"))
            .unwrap()
            .unwrap()
            .0
            .private
    );
}

#[tokio::test]
async fn bad_session_id_is_404() {
    let u = ui();
    assert_eq!(
        get(&u, "/sessions/cc:..%2Fx").await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        get(&u, "/sessions/cc:nope").await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn root_redirects() {
    let u = ui();
    let r = get(&u, "/").await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(r.headers["location"], "/sessions");
    let st = u.store();
    carryover_gate::Gate::new(&st, carryover_clean::Redactor::builtin())
        .request_context("t", "zebra", "r")
        .unwrap();
    let r = get(&u, "/").await;
    assert_eq!(r.headers["location"], "/requests");
}

#[tokio::test]
async fn stylesheet_is_served() {
    let u = ui();
    let r = get(&u, "/static/style.css").await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.headers["content-type"], "text/css; charset=utf-8");
}
