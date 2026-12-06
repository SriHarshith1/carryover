//! Audit log and facts pages (read only).

use crate::html::{esc, page, url};
use crate::{Shared, with_store};
use axum::extract::State;
use axum::response::{Html, IntoResponse, Response};

pub async fn audit(State(state): Shared) -> Response {
    with_store(&state, |st| {
        let mut body = String::from(
            "<h1>Audit log</h1><p class=\"muted\">Every request, decision and export. IDs, counts and hashes only.</p>\
             <table><tr><th>Time</th><th>Request</th><th>Event</th><th>Detail</th></tr>",
        );
        for e in st.audit_log(200)? {
            body.push_str(&format!(
                "<tr><td>{}</td><td class=\"meta\">{}</td><td>{}</td><td class=\"meta\">{}</td></tr>",
                e.ts.format("%Y-%m-%d %H:%M:%S"),
                esc(e.request.as_deref().unwrap_or("")),
                esc(&e.event),
                esc(&e.detail)
            ));
        }
        body.push_str("</table>");
        Ok(Html(page("Audit", &body)).into_response())
    })
    .await
}

pub async fn facts(State(state): Shared) -> Response {
    with_store(&state, |st| {
        let ids: Vec<_> = st.list_sessions()?.into_iter().map(|s| s.id).collect();
        let facts = st.facts_for(&ids)?;
        let mut body = String::from("<h1>Facts</h1>");
        if facts.is_empty() {
            body.push_str("<p class=\"muted\">No facts yet. Facts come from local Ollama in a later version.</p>");
        }
        for f in facts {
            body.push_str(&format!(
                "<div class=\"hit-session\">{} <span class=\"meta\">{} · <a href=\"/sessions/{}\">{}/{}</a></span></div>",
                esc(&f.text),
                esc(&f.kind),
                url(f.source.session.as_str()),
                esc(f.source.session.as_str()),
                esc(&f.source.turn)
            ));
        }
        Ok(Html(page("Facts", &body)).into_response())
    })
    .await
}
