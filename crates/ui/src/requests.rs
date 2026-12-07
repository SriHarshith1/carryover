//! Approval queue: list, detail, preview, approve, block.

use crate::html::{csrf_field, esc, notice, page, url};
use crate::sessions::{grouped_hits, search_box};
use crate::{Shared, forbidden_csrf, not_found, redirect, with_store};
use axum::Form;
use axum::extract::{Path, Query, State};
use axum::response::{Html, IntoResponse, Response};
use carryover_clean::Redactor;
use carryover_format::{Request, RequestStatus, SessionId};
use carryover_gate::{Gate, GateError, PackOptions, Preview};
use carryover_store::Store;
use serde::Deserialize;

#[derive(Deserialize)]
pub struct PackForm {
    #[serde(default)]
    pub csrf: String,
    #[serde(default)]
    pub sessions: String,
    pub sidechain: Option<String>,
    #[serde(default)]
    pub seen_hash: String,
}

impl PackForm {
    pub fn opts(&self) -> PackOptions {
        PackOptions {
            include_sidechain: self.sidechain.as_deref() == Some("1"),
        }
    }

    /// IDs split by spaces. `Err` names the first bad one.
    pub fn ids(&self) -> Result<Vec<SessionId>, String> {
        self.sessions
            .split_whitespace()
            .map(|s| SessionId::parse(s).map_err(|_| format!("Not a session ID: {s}")))
            .collect()
    }
}

#[derive(Deserialize)]
pub struct DetailQuery {
    q: Option<String>,
}

#[derive(Deserialize)]
pub struct CsrfForm {
    #[serde(default)]
    csrf: String,
}

fn gate(st: &Store) -> Gate<'_> {
    Gate::new(st, Redactor::builtin())
}

fn title_of(st: &Store, id: &SessionId) -> String {
    st.session(id)
        .ok()
        .flatten()
        .and_then(|(s, _)| s.title)
        .unwrap_or_else(|| "untitled".into())
}

pub async fn list(State(state): Shared) -> Response {
    with_store(&state, |st| {
        gate(st).sweep()?;
        let mut body = String::from("<h1>Requests</h1>");
        let pending = st.requests(Some(RequestStatus::Pending), 100)?;
        if pending.is_empty() {
            body.push_str("<p class=\"muted\">No pending requests. An MCP client asks with <code>request_context</code>.</p>");
        }
        for r in &pending {
            body.push_str(&format!(
                "<div class=\"hit-session\"><a href=\"/requests/{}\">{}</a> <span class=\"meta\">from {} · {} min ago</span>\
                 <div class=\"snippet\">Reason: {}</div><div class=\"snippet\">Query: {}</div>",
                url(&r.id),
                esc(&r.id),
                esc(&r.client),
                jiff::Timestamp::now().duration_since(r.created).as_mins(),
                esc(&r.reason),
                esc(&r.query)
            ));
            for id in &r.sessions {
                body.push_str(&format!(
                    "<div class=\"snippet\">Suggested: {} <span class=\"meta\">{}</span></div>",
                    esc(&title_of(st, id)),
                    esc(id.as_str())
                ));
            }
            body.push_str("</div>");
        }
        body.push_str("<h2>Recent decisions</h2><table><tr><th>Request</th><th>Client</th><th>Status</th><th>Sessions</th></tr>");
        for r in st
            .requests(None, 40)?
            .into_iter()
            .filter(|r| r.status != RequestStatus::Pending)
            .take(20)
        {
            body.push_str(&format!(
                "<tr><td>{}</td><td>{}</td><td>{}</td><td class=\"meta\">{}</td></tr>",
                esc(&r.id),
                esc(&r.client),
                r.status.as_str(),
                esc(&ids_text(&r.sessions))
            ));
        }
        body.push_str("</table>");
        Ok(Html(page("Requests", &body)).into_response())
    })
    .await
}

fn ids_text(ids: &[SessionId]) -> String {
    ids.iter()
        .map(SessionId::as_str)
        .collect::<Vec<_>>()
        .join(" ")
}

/// The sessions form shared by request detail and export.
pub fn pack_form(action: &str, csrf: &str, sessions: &str, sidechain: bool) -> String {
    format!(
        "<form method=\"post\" action=\"{action}\">{}<p><label>Sessions (up to 3 IDs, split by spaces)<br>\
         <input type=\"text\" name=\"sessions\" value=\"{}\"></label></p>\
         <p><label><input type=\"checkbox\" name=\"sidechain\" value=\"1\"{}> Include subagent turns</label></p>\
         <button>Preview</button></form>",
        csrf_field(csrf),
        esc(sessions),
        if sidechain { " checked" } else { "" }
    )
}

fn request_head(r: &Request) -> String {
    format!(
        "<h1>Request {}</h1><p class=\"meta\">from {} · {}</p><p>Reason: {}</p><p>Query: {}</p>",
        esc(&r.id),
        esc(&r.client),
        r.status.as_str(),
        esc(&r.reason),
        esc(&r.query)
    )
}

pub async fn detail(
    State(state): Shared,
    Path(id): Path<String>,
    Query(q): Query<DetailQuery>,
) -> Response {
    let q = q.q.unwrap_or_default();
    with_store(&state.clone(), move |st| {
        gate(st).sweep()?;
        let Some(r) = st.request(&id)? else {
            return Ok(not_found());
        };
        let mut body = request_head(&r);
        if r.status != RequestStatus::Pending {
            body.push_str(&notice("This request is no longer pending.", true));
            return Ok(Html(page("Request", &body)).into_response());
        }
        // Suggestions were frozen at request time: drop sessions that are
        // private or gone now.
        let live: Vec<_> = st
            .list_sessions()?
            .into_iter()
            .filter(|s| !s.private)
            .map(|s| s.id)
            .collect();
        let suggested: Vec<_> = r
            .sessions
            .iter()
            .filter(|s| live.contains(s))
            .cloned()
            .collect();
        for sid in &suggested {
            body.push_str(&format!(
                "<div class=\"snippet\">Suggested: <a href=\"/sessions/{}\">{}</a> <span class=\"meta\">{}</span></div>",
                url(sid.as_str()),
                esc(&title_of(st, sid)),
                esc(sid.as_str())
            ));
        }
        body.push_str(&pack_form(
            &format!("/requests/{}/preview", url(&r.id)),
            &state.csrf,
            &ids_text(&suggested),
            false,
        ));
        body.push_str(&format!(
            "<form method=\"post\" action=\"/requests/{}/block\">{}<p><button class=\"danger\">Block</button></p></form>",
            url(&r.id),
            csrf_field(&state.csrf)
        ));
        body.push_str("<h2>Find other sessions</h2>");
        body.push_str(&search_box(&q, &format!("/requests/{}", url(&r.id))));
        if !q.trim().is_empty() {
            body.push_str(&grouped_hits(st, &q)?);
        }
        Ok(Html(page("Request", &body)).into_response())
    })
    .await
}

/// The preview block plus a confirm form with the same fields.
pub fn preview_html(p: &Preview, action: &str, button: &str, csrf: &str, f: &PackForm) -> String {
    format!(
        "<p class=\"meta\">{} redactions · {} turns left out for size · {} bytes</p>\
         <form method=\"post\" action=\"{action}\">{}\
         <input type=\"hidden\" name=\"sessions\" value=\"{}\">{}\
         <input type=\"hidden\" name=\"seen_hash\" value=\"{}\"><button>{button}</button></form>\
         <pre class=\"pack\">{}</pre>",
        p.redactions,
        p.omitted_turns,
        p.text.len(),
        csrf_field(csrf),
        esc(&f.sessions),
        if f.opts().include_sidechain {
            "<input type=\"hidden\" name=\"sidechain\" value=\"1\">"
        } else {
            ""
        },
        esc(&p.hash),
        esc(&p.text)
    )
}

pub fn error_text(e: &GateError) -> String {
    match e {
        GateError::Changed => "The sessions changed after the preview. Preview again.".into(),
        GateError::NotPending => "This request is no longer pending.".into(),
        e => format!("Not exported: {e}."),
    }
}

pub async fn preview(
    State(state): Shared,
    Path(id): Path<String>,
    Form(f): Form<PackForm>,
) -> Response {
    if !crate::guard::check_csrf(&state, &f.csrf) {
        return forbidden_csrf();
    }
    with_store(&state.clone(), move |st| {
        let Some(r) = st.request(&id)? else {
            return Ok(not_found());
        };
        let mut body = request_head(&r);
        let action = format!("/requests/{}/preview", url(&r.id));
        let ids = match f.ids() {
            Ok(ids) => ids,
            Err(msg) => {
                body.push_str(&notice(&msg, true));
                body.push_str(&pack_form(
                    &action,
                    &state.csrf,
                    &f.sessions,
                    f.opts().include_sidechain,
                ));
                return Ok(Html(page("Preview", &body)).into_response());
            }
        };
        match gate(st).preview(&ids, f.opts()) {
            Ok(p) => body.push_str(&preview_html(
                &p,
                &format!("/requests/{}/approve", url(&r.id)),
                "Approve and send",
                &state.csrf,
                &f,
            )),
            Err(e) => {
                body.push_str(&notice(&error_text(&e), true));
                body.push_str(&pack_form(
                    &action,
                    &state.csrf,
                    &f.sessions,
                    f.opts().include_sidechain,
                ));
            }
        }
        Ok(Html(page("Preview", &body)).into_response())
    })
    .await
}

pub async fn approve(
    State(state): Shared,
    Path(id): Path<String>,
    Form(f): Form<PackForm>,
) -> Response {
    if !crate::guard::check_csrf(&state, &f.csrf) {
        return forbidden_csrf();
    }
    with_store(&state.clone(), move |st| {
        let result = f.ids().map_err(|m| m.to_string()).and_then(|ids| {
            gate(st)
                .approve(&id, &ids, f.opts(), &f.seen_hash)
                .map_err(|e| error_text(&e))
        });
        match result {
            Ok(()) => Ok(redirect("/requests")),
            Err(msg) => {
                let mut body = format!("<h1>Request {}</h1>", esc(&id));
                body.push_str(&notice(&msg, true));
                body.push_str(&format!(
                    "<p><a href=\"/requests/{}\">Back to the request</a></p>",
                    url(&id)
                ));
                Ok(Html(page("Not approved", &body)).into_response())
            }
        }
    })
    .await
}

pub async fn block(
    State(state): Shared,
    Path(id): Path<String>,
    Form(f): Form<CsrfForm>,
) -> Response {
    if !crate::guard::check_csrf(&state, &f.csrf) {
        return forbidden_csrf();
    }
    with_store(&state, move |st| match gate(st).block(&id) {
        Ok(()) => Ok(redirect("/requests")),
        Err(GateError::UnknownRequest) => Ok(not_found()),
        Err(e) => Ok(Html(page("Request", &notice(&error_text(&e), true))).into_response()),
    })
    .await
}
