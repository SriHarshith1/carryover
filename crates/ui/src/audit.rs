//! Audit log page (read only).

use crate::html::{esc, page};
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
                e.ts.strftime("%Y-%m-%d %H:%M:%S"),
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
