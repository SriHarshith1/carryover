//! Paste pack: preview up to 3 sessions, then copy to the clipboard.

use crate::html::{esc, notice, page};
use crate::requests::{PackForm, error_text, pack_form, preview_html};
use crate::{Shared, forbidden_csrf, with_store};
use axum::Form;
use axum::extract::{Query, State};
use axum::response::{Html, IntoResponse, Response};
use carryover_clean::Redactor;
use carryover_gate::Gate;
use serde::Deserialize;
use std::time::Duration;

pub const CLEAR_AFTER: Duration = Duration::from_secs(120);

#[derive(Deserialize)]
pub struct ExportQuery {
    sessions: Option<String>,
}

const INTRO: &str = "<h1>Export</h1><p class=\"muted\">Copy up to 3 sessions as one text pack to paste into another assistant. Use it as context only.</p>";

pub async fn form(State(state): Shared, Query(q): Query<ExportQuery>) -> Response {
    let sessions = q.sessions.unwrap_or_default().replace(',', " ");
    let body = format!(
        "{INTRO}{}",
        pack_form("/export/preview", &state.csrf, &sessions, false)
    );
    Html(page("Export", &body)).into_response()
}

pub async fn preview(State(state): Shared, Form(f): Form<PackForm>) -> Response {
    if !crate::guard::check_csrf(&state, &f.csrf) {
        return forbidden_csrf();
    }
    with_store(&state.clone(), move |st| {
        let mut body = String::from(INTRO);
        let res = f.ids().map_err(|m| m.to_string()).and_then(|ids| {
            Gate::new(st, Redactor::builtin())
                .preview(&ids, f.opts())
                .map_err(|e| error_text(&e))
        });
        match res {
            Ok(p) => body.push_str(&preview_html(
                &p,
                "/export/copy",
                "Copy to clipboard",
                &state.csrf,
                &f,
            )),
            Err(msg) => {
                body.push_str(&notice(&msg, true));
                body.push_str(&pack_form(
                    "/export/preview",
                    &state.csrf,
                    &f.sessions,
                    f.opts().include_sidechain,
                ));
            }
        }
        Ok(Html(page("Export", &body)).into_response())
    })
    .await
}

pub async fn copy(State(state): Shared, Form(f): Form<PackForm>) -> Response {
    if !crate::guard::check_csrf(&state, &f.csrf) {
        return forbidden_csrf();
    }
    let clip = state.clipboard.clone();
    let clears = state.clears.clone();
    with_store(&state.clone(), move |st| {
        let gate = Gate::new(st, Redactor::builtin());
        let res = f.ids().map_err(|m| m.to_string()).and_then(|ids| {
            gate.paste_preview(&ids, f.opts(), &f.seen_hash)
                .map(|p| (ids, p))
                .map_err(|e| error_text(&e))
        });
        let body = match res {
            Ok((ids, p)) => match clip.set(&p.text) {
                Ok(()) => {
                    // Audit only what really reached the clipboard.
                    gate.record_paste(&ids, &p)?;
                    clears.add(crate::clipboard::hash(&p.text));
                    crate::clipboard::clear_later(
                        clip.clone(),
                        crate::clipboard::hash(&p.text),
                        CLEAR_AFTER,
                    );
                    format!(
                        "{INTRO}{}<p class=\"meta\">{} bytes · {}</p>",
                        notice("Copied. The clipboard is cleared in 2 minutes.", false),
                        p.text.len(),
                        esc(&p.hash)
                    )
                }
                Err(_) => format!("{INTRO}{}", notice("Could not reach the clipboard.", true)),
            },
            Err(msg) => format!("{INTRO}{}", notice(&msg, true)),
        };
        Ok(Html(page("Export", &body)).into_response())
    })
    .await
}
