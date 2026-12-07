//! Facts page: pending count, Ollama status, run button, active facts.

use crate::html::{csrf_field, esc, page, url};
use crate::{Shared, forbidden_csrf, redirect, with_store};
use axum::Form;
use axum::extract::State;
use axum::response::{Html, IntoResponse, Response};
use carryover_facts::{Config, OllamaClient, RunReport, run_pending};
use std::sync::{Arc, Mutex, MutexGuard};

/// The UI's background facts run.
#[derive(Debug, Clone, Default)]
pub enum FactsJob {
    #[default]
    Idle,
    Running,
    Done(RunReport),
    Failed(&'static str),
}

fn job(m: &Mutex<FactsJob>) -> MutexGuard<'_, FactsJob> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn status_html(j: &FactsJob) -> String {
    let line = |s: &str| format!("<p class=\"meta\">{}</p>", esc(s));
    match j {
        FactsJob::Idle => String::new(),
        FactsJob::Running => line("Running…"),
        FactsJob::Done(r) => {
            let mut s: String = r.summary().lines().map(line).collect();
            if let Some(kind) = r.ollama {
                s.push_str(&line(&format!(
                    "Ollama not ready ({kind}). Facts stay pending."
                )));
            }
            s
        }
        FactsJob::Failed("no_model") => {
            line("No model set. Add [facts] model = \"<name>\" to ~/.carryover/config.toml.")
        }
        FactsJob::Failed("cloud_model") => line(
            "Refused: the model is an Ollama cloud model. It sends text off this Mac. Use a local model.",
        ),
        FactsJob::Failed("busy") => line("Another facts run is active."),
        FactsJob::Failed(kind) => line(&format!("Facts run failed ({kind}).")),
    }
}

pub async fn facts_page(State(state): Shared) -> Response {
    let j = job(&state.facts_job).clone();
    let csrf = state.csrf.clone();
    with_store(&state, move |st| {
        let pending = st.facts_pending()?.len();
        let ids: Vec<_> = st.list_sessions()?.into_iter().map(|s| s.id).collect();
        let facts = st.facts_for(&ids)?;
        let mut body = String::from("<h1>Facts</h1>");
        body.push_str(&format!(
            "<p>{pending} sessions waiting for facts.</p>{}",
            status_html(&j)
        ));
        let disabled = if matches!(j, FactsJob::Running) {
            " disabled"
        } else {
            ""
        };
        body.push_str(&format!(
            "<form method=\"post\" action=\"/facts/run\">{}<button type=\"submit\"{disabled}>Run facts now</button></form>",
            csrf_field(&csrf)
        ));
        if facts.is_empty() {
            body.push_str("<p class=\"muted\">No facts yet. Run facts with a local Ollama model.</p>");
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

#[derive(serde::Deserialize)]
pub struct RunForm {
    #[serde(default)]
    csrf: String,
}

pub async fn facts_run(State(state): Shared, Form(f): Form<RunForm>) -> Response {
    if !crate::guard::check_csrf(&state, &f.csrf) {
        return forbidden_csrf();
    }
    {
        let mut j = job(&state.facts_job);
        if matches!(*j, FactsJob::Running) {
            return redirect("/facts");
        }
        *j = FactsJob::Running;
    }
    let st = Arc::clone(&state);
    tokio::task::spawn_blocking(move || {
        let res = Config::load(&st.home)
            .map_err(|_| "config")
            .and_then(|cfg| {
                let client = OllamaClient::new(&cfg.facts).map_err(|e| e.kind())?;
                run_pending(&st.home, &client, &cfg.facts, None).map_err(|e| e.kind())
            });
        let n = |v: usize| v.to_string();
        match &res {
            Ok(r) => carryover_store::log_event(
                &st.home,
                "facts_run",
                &[
                    ("from", "ui"),
                    ("done", &n(r.done)),
                    ("added", &n(r.facts_added)),
                    ("pending", &n(r.kept_pending)),
                ],
            ),
            Err(kind) => carryover_store::log_event(
                &st.home,
                "facts_run",
                &[("from", "ui"), ("error", kind)],
            ),
        }
        *job(&st.facts_job) = match res {
            Ok(r) => FactsJob::Done(r),
            Err(kind) => FactsJob::Failed(kind),
        };
    });
    redirect("/facts")
}
