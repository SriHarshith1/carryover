mod common;

use axum::http::StatusCode;
use carryover_ui::clipboard::{Clipboard, FakeClipboard, clear_later};
use common::*;
use std::sync::Arc;
use std::time::Duration;

fn seen_hash(body: &str) -> String {
    let i = body
        .find("name=\"seen_hash\" value=\"")
        .expect("seen_hash field")
        + 24;
    body[i..].split('"').next().unwrap().to_string()
}

#[tokio::test]
async fn export_form_prefills_sessions() {
    let u = ui();
    let r = get(&u, "/export?sessions=cc:aaa").await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("value=\"cc:aaa\""), "{}", r.body);
}

#[tokio::test]
async fn copy_uses_clipboard_and_audits_paste() {
    let u = ui();
    let form = format!("csrf={CSRF}&sessions=cc%3Aaaa");
    let p = post(&u, "/export/preview", &form).await;
    assert_eq!(p.status, StatusCode::OK);
    let hash = seen_hash(&p.body);
    let c = post(&u, "/export/copy", &format!("{form}&seen_hash={hash}")).await;
    assert!(
        c.body
            .contains("Copied. The clipboard is cleared in 2 minutes."),
        "{}",
        c.body
    );
    let text = u.state.clipboard.get().unwrap();
    assert!(text.starts_with("# Carryover context") && text.contains("zebra one"));
    let log = u.store().audit_log(1).unwrap();
    assert_eq!(log[0].event, "paste");
}

#[test]
fn clear_later_clears_only_unchanged() {
    let clip: Arc<dyn Clipboard> = Arc::new(FakeClipboard::default());
    clip.set("pack text").unwrap();
    clear_later(
        clip.clone(),
        carryover_ui::clipboard::hash("pack text"),
        Duration::from_millis(50),
    );
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(clip.get().unwrap(), "");

    clip.set("pack text").unwrap();
    clear_later(
        clip.clone(),
        carryover_ui::clipboard::hash("pack text"),
        Duration::from_millis(50),
    );
    clip.set("something the user copied").unwrap();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(clip.get().unwrap(), "something the user copied");
}

#[tokio::test]
async fn shutdown_clears_pending_pack() {
    let u = ui();
    let form = format!("csrf={CSRF}&sessions=cc%3Aaaa");
    let hash = seen_hash(&post(&u, "/export/preview", &form).await.body);
    post(&u, "/export/copy", &format!("{form}&seen_hash={hash}")).await;
    assert!(u.state.clipboard.get().unwrap().contains("zebra one"));
    carryover_ui::clear_pending(&u.state);
    assert_eq!(u.state.clipboard.get().unwrap(), "", "pack cleared at exit");
}

#[tokio::test]
async fn shutdown_keeps_other_clipboard_text() {
    let u = ui();
    let form = format!("csrf={CSRF}&sessions=cc%3Aaaa");
    let hash = seen_hash(&post(&u, "/export/preview", &form).await.body);
    post(&u, "/export/copy", &format!("{form}&seen_hash={hash}")).await;
    u.state.clipboard.set("user copied this").unwrap();
    carryover_ui::clear_pending(&u.state);
    assert_eq!(u.state.clipboard.get().unwrap(), "user copied this");
}
