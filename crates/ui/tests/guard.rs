mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use common::*;

#[test]
fn bind_addr_is_loopback() {
    let a = carryover_ui::bind_addr(0);
    assert!(a.ip().is_loopback());
    assert_eq!(a.ip().to_string(), "127.0.0.1");
}

#[tokio::test]
async fn wrong_host_is_403() {
    let u = ui();
    for host in [
        "evil.com:7000",
        "127.0.0.1:7001",
        "attacker.127.0.0.1.nip.io:7000",
    ] {
        let req = Request::get("/sessions")
            .header("host", host)
            .header("cookie", format!("carryover_auth={TOKEN}"))
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            send(u.app(), req).await.status,
            StatusCode::FORBIDDEN,
            "{host}"
        );
    }
}

fn host_req(host: &str) -> Request<Body> {
    Request::get("/sessions")
        .header("host", host)
        .header("cookie", format!("carryover_auth={TOKEN}"))
        .body(Body::empty())
        .unwrap()
}

#[tokio::test]
async fn host_ok_accepts_label_and_loopback_fallback() {
    let u = ui();
    let r = send(u.app(), host_req("testlabel0000000.localhost:7000")).await;
    assert_eq!(r.status, StatusCode::OK);
    let r = send(u.app(), host_req("127.0.0.1:7000")).await;
    assert_eq!(r.status, StatusCode::OK);
    let r = send(u.app(), host_req("localhost:7000")).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert!(r.body.contains("bad host"), "{}", r.body);
    let r = send(u.app(), host_req("other.localhost:7000")).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn origin_label_accepted_for_post() {
    let u = ui();
    let mut req = post_req("/sessions/cc:aaa/private", "private=1&csrf=wrong");
    req.headers_mut().insert(
        "origin",
        "http://testlabel0000000.localhost:7000".parse().unwrap(),
    );
    req.headers_mut()
        .insert("sec-fetch-site", "same-origin".parse().unwrap());
    let r = send(u.app(), req).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert!(r.body.contains("bad csrf token"), "{}", r.body);
}

#[test]
fn ui_url_uses_label_host() {
    assert_eq!(carryover_ui::ui_host("abcd", 4100), "abcd.localhost:4100");
}

#[test]
fn stale_ui_json_is_not_trusted() {
    let dir = tempfile::tempdir().unwrap();
    let other = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = other.local_addr().unwrap().port();
    std::fs::write(
        dir.path().join("ui.json"),
        format!(r#"{{"port":{port},"pid":1,"token":"abc","label":"deadbeefdeadbeef"}}"#),
    )
    .unwrap();
    let t = std::thread::spawn(move || {
        // Accept and answer like some other local server.
        if let Ok((mut s, _)) = other.accept() {
            use std::io::{Read, Write};
            let mut b = [0u8; 512];
            let _ = s.read(&mut b);
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nhi");
        }
    });
    assert_eq!(carryover_ui::running_for_test(dir.path()), None);
    let _ = t.join();
}

#[tokio::test]
async fn no_cookie_is_403() {
    let u = ui();
    let req = Request::get("/sessions")
        .header("host", HOST)
        .body(Body::empty())
        .unwrap();
    let r = send(u.app(), req).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert!(!r.body.contains("alpha"));
}

#[tokio::test]
async fn token_sets_cookie_and_redirects() {
    let u = ui();
    let req = Request::get(format!("/export?sessions=cc:aaa&t={TOKEN}"))
        .header("host", HOST)
        .body(Body::empty())
        .unwrap();
    let r = send(u.app(), req).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let cookie = r.headers["set-cookie"].to_str().unwrap();
    assert!(cookie.starts_with(&format!("carryover_auth={TOKEN}")));
    assert!(
        cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"),
        "{cookie}"
    );
    let loc = r.headers["location"].to_str().unwrap();
    assert_eq!(loc, "/export?sessions=cc:aaa");
    let bad = Request::get("/sessions?t=wrong")
        .header("host", HOST)
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(u.app(), bad).await.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn wrong_cookie_is_403() {
    let u = ui();
    let req = Request::get("/sessions")
        .header("host", HOST)
        .header("cookie", "carryover_auth=tok12")
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(u.app(), req).await.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn post_without_csrf_is_403() {
    let u = ui();
    let r = post(&u, "/sessions/cc:aaa/private", "private=1").await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = post(&u, "/sessions/cc:aaa/private", "private=1&csrf=bad").await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let st = u.store();
    assert!(!st.list_sessions().unwrap().iter().any(|s| s.private));
}

#[tokio::test]
async fn post_cross_origin_is_403() {
    let u = ui();
    let mut req = post_req(
        "/sessions/cc:aaa/private",
        &format!("private=1&csrf={CSRF}"),
    );
    req.headers_mut()
        .insert("origin", "http://evil.com".parse().unwrap());
    assert_eq!(send(u.app(), req).await.status, StatusCode::FORBIDDEN);
    let mut req = post_req(
        "/sessions/cc:aaa/private",
        &format!("private=1&csrf={CSRF}"),
    );
    req.headers_mut()
        .insert("sec-fetch-site", "cross-site".parse().unwrap());
    assert_eq!(send(u.app(), req).await.status, StatusCode::FORBIDDEN);
    assert!(!u.store().list_sessions().unwrap().iter().any(|s| s.private));
}

/// Browsers send `Origin: null` on a same-origin form POST from a page with a
/// strict referrer policy. `Sec-Fetch-Site` (set by the browser) proves it is ours.
#[tokio::test]
async fn post_from_browser_with_null_origin_is_allowed() {
    let u = ui();
    let mut req = post_req(
        "/sessions/cc:aaa/private",
        &format!("private=1&csrf={CSRF}"),
    );
    req.headers_mut().insert("origin", "null".parse().unwrap());
    req.headers_mut()
        .insert("sec-fetch-site", "same-origin".parse().unwrap());
    let r = send(u.app(), req).await;
    assert_ne!(r.status, StatusCode::FORBIDDEN, "{}", r.body);
    assert!(u.store().list_sessions().unwrap().iter().any(|s| s.private));
}

#[tokio::test]
async fn post_with_null_origin_not_same_origin_is_403() {
    let u = ui();
    for site in [Some("cross-site"), Some("same-site"), None] {
        let mut req = post_req(
            "/sessions/cc:aaa/private",
            &format!("private=1&csrf={CSRF}"),
        );
        req.headers_mut().insert("origin", "null".parse().unwrap());
        if let Some(s) = site {
            req.headers_mut()
                .insert("sec-fetch-site", s.parse().unwrap());
        }
        assert_eq!(
            send(u.app(), req).await.status,
            StatusCode::FORBIDDEN,
            "{site:?}"
        );
    }
    assert!(!u.store().list_sessions().unwrap().iter().any(|s| s.private));
}

#[tokio::test]
async fn security_headers_present() {
    let u = ui();
    for r in [
        get(&u, "/sessions").await,
        send(
            u.app(),
            Request::get("/")
                .header("host", "x")
                .body(Body::empty())
                .unwrap(),
        )
        .await,
    ] {
        assert_eq!(
            r.headers["content-security-policy"],
            "default-src 'none'; style-src 'self'; form-action 'self'; frame-ancestors 'none'"
        );
        assert_eq!(r.headers["x-frame-options"], "DENY");
        assert_eq!(r.headers["referrer-policy"], "same-origin");
        assert_eq!(r.headers["cache-control"], "no-store");
        assert_eq!(r.headers["x-content-type-options"], "nosniff");
    }
}

#[test]
fn live_ui_json_is_trusted() {
    let u = ui();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let listener = rt
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut state = u.state.clone();
    state.port = port;
    rt.spawn(async move { axum::serve(listener, carryover_ui::router(state)).await });
    std::fs::write(
        u.state.home.join("ui.json"),
        format!(r#"{{"port":{port},"pid":1,"token":"{TOKEN}","label":"testlabel0000000"}}"#),
    )
    .unwrap();
    let got = std::thread::spawn({
        let home = u.state.home.clone();
        move || carryover_ui::running_for_test(&home)
    })
    .join()
    .unwrap();
    assert_eq!(got, Some(port));
}
