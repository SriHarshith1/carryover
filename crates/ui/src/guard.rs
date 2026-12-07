//! One middleware in front of every route: Host check (DNS rebinding),
//! token cookie, POST origin checks, and the security headers.

use crate::AppState;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use std::sync::Arc;

pub const COOKIE: &str = "carryover_auth";
pub const CSP: &str =
    "default-src 'none'; style-src 'self'; form-action 'self'; frame-ancestors 'none'";

pub fn ct_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Handlers call this with the form's `csrf` field before any change.
pub fn check_csrf(state: &AppState, got: &str) -> bool {
    ct_eq(got, &state.csrf)
}

fn host_ok(state: &AppState, headers: &HeaderMap) -> bool {
    let Some(h) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    // Plain `localhost` is refused: it shares cookies with every local port.
    h == crate::ui_host(&state.label, state.port) || h == format!("127.0.0.1:{}", state.port)
}

fn cookie_ok(state: &AppState, headers: &HeaderMap) -> bool {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .any(|(k, v)| k == COOKIE && ct_eq(v, &state.token))
}

fn origin_ok(state: &AppState, headers: &HeaderMap) -> bool {
    let origin = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok());
    let site = headers.get("sec-fetch-site").and_then(|v| v.to_str().ok());
    let same_origin = site == Some("same-origin");
    let origin_ok = origin.is_none_or(|o| {
        o == format!("http://{}", crate::ui_host(&state.label, state.port))
            || o == format!("http://127.0.0.1:{}", state.port)
            // A browser sends `Origin: null` for some same-origin form posts.
            // Accept it only with the browser-set `Sec-Fetch-Site: same-origin`.
            || (o == "null" && same_origin)
    });
    origin_ok && site.is_none_or(|s| s == "same-origin")
}

fn forbidden(why: &str) -> Response {
    (StatusCode::FORBIDDEN, format!("forbidden: {why}\n")).into_response()
}

/// `?t=<token>` on a GET: set the cookie and redirect to the same URL
/// without `t`.
fn token_login(state: &AppState, req: &Request<Body>) -> Option<Response> {
    if req.method() != Method::GET {
        return None;
    }
    let query = req.uri().query()?;
    let mut token = None;
    let mut rest = Vec::new();
    for part in query.split('&') {
        match part.split_once('=') {
            Some(("t", v)) => token = Some(v),
            _ => rest.push(part),
        }
    }
    let token = token?;
    if !ct_eq(token, &state.token) {
        return Some(forbidden("bad token"));
    }
    let mut loc = req.uri().path().to_string();
    if !rest.is_empty() {
        loc.push('?');
        loc.push_str(&rest.join("&"));
    }
    let cookie = format!(
        "{COOKIE}={}; HttpOnly; SameSite=Strict; Path=/",
        state.token
    );
    Some(
        (
            StatusCode::SEE_OTHER,
            [(header::LOCATION, loc), (header::SET_COOKIE, cookie)],
        )
            .into_response(),
    )
}

fn secure(mut r: Response) -> Response {
    let h = r.headers_mut();
    for (k, v) in [
        ("content-security-policy", CSP),
        ("x-frame-options", "DENY"),
        ("referrer-policy", "same-origin"),
        ("cache-control", "no-store"),
        ("x-content-type-options", "nosniff"),
    ] {
        h.insert(k, HeaderValue::from_static(v));
    }
    r
}

pub async fn guard(State(state): State<Arc<AppState>>, req: Request<Body>, next: Next) -> Response {
    if !host_ok(&state, req.headers()) {
        return secure(forbidden("bad host"));
    }
    if let Some(r) = token_login(&state, &req) {
        return secure(r);
    }
    if !cookie_ok(&state, req.headers()) {
        return secure(forbidden("open the URL that carryover ui printed"));
    }
    if req.method() == Method::POST && !origin_ok(&state, req.headers()) {
        return secure(forbidden("cross-origin request"));
    }
    secure(next.run(req).await)
}
