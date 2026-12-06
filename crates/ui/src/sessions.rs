//! Session list, grouped search, session view and the private toggle.

use crate::html::{csrf_field, esc, page, url};
use crate::{Shared, forbidden_csrf, not_found, redirect, with_store};
use axum::Form;
use axum::extract::{Path, Query, State};
use axum::response::{Html, IntoResponse, Response};
use carryover_format::{Role, Session, SessionId, Turn, main_thread};
use serde::Deserialize;

#[derive(Deserialize)]
pub struct ListQuery {
    q: Option<String>,
}

fn badges(s: &Session) -> String {
    let mut b = String::new();
    if s.private {
        b.push_str(" <span class=\"badge private\">private</span>");
    }
    match s.status {
        carryover_format::SessionStatus::Ok => {}
        carryover_format::SessionStatus::Partial => {
            b.push_str(" <span class=\"badge\">partial</span>")
        }
        carryover_format::SessionStatus::SourceMissing => {
            b.push_str(" <span class=\"badge\">source missing</span>")
        }
    }
    b
}

fn title(s: &Session) -> String {
    esc(s.title.as_deref().unwrap_or("untitled"))
}

pub fn search_box(q: &str, action: &str) -> String {
    format!(
        "<form method=\"get\" action=\"{action}\"><input type=\"search\" name=\"q\" value=\"{}\" placeholder=\"Search sessions\"> <button class=\"secondary\">Search</button></form>",
        esc(q)
    )
}

/// Hits grouped by session: one block per session, at most 3 snippets.
pub fn grouped_hits(st: &carryover_store::Store, q: &str) -> anyhow::Result<String> {
    let mut groups: Vec<(SessionId, Option<String>, Vec<String>)> = Vec::new();
    for h in st.search(q, 200)? {
        match groups.iter_mut().find(|g| g.0 == h.session) {
            Some(g) => {
                if g.2.len() < 3 {
                    g.2.push(h.snippet);
                }
            }
            None => groups.push((h.session, h.title, vec![h.snippet])),
        }
    }
    if groups.is_empty() {
        return Ok("<p class=\"muted\">No matches.</p>".into());
    }
    let mut out = String::new();
    for (id, t, snippets) in groups {
        out.push_str(&format!(
            "<div class=\"hit-session\"><a href=\"/sessions/{}\">{}</a> <span class=\"meta\">{}</span>",
            url(id.as_str()),
            esc(t.as_deref().unwrap_or("untitled")),
            esc(id.as_str())
        ));
        for s in snippets {
            out.push_str(&format!("<div class=\"snippet\">{}</div>", esc(&s)));
        }
        out.push_str("</div>");
    }
    Ok(out)
}

pub async fn list(State(state): Shared, Query(q): Query<ListQuery>) -> Response {
    let q = q.q.unwrap_or_default();
    with_store(&state, move |st| {
        let mut body = String::from("<h1>Sessions</h1>");
        body.push_str(&search_box(&q, "/sessions"));
        if !q.trim().is_empty() {
            body.push_str(&grouped_hits(st, &q)?);
            return Ok(Html(page("Search", &body)).into_response());
        }
        body.push_str("<table><tr><th>Title</th><th>Ended</th><th>Folder</th><th>Turns</th><th>ID</th></tr>");
        for s in st.list_sessions()? {
            body.push_str(&format!(
                "<tr><td><a href=\"/sessions/{}\">{}</a>{}</td><td>{}</td><td>{}</td><td>{}</td><td class=\"meta\">{}</td></tr>",
                url(s.id.as_str()),
                title(&s),
                badges(&s),
                s.ended.strftime("%Y-%m-%d %H:%M"),
                esc(s.folder.as_deref().unwrap_or("")),
                s.turns,
                esc(s.id.as_str())
            ));
        }
        body.push_str("</table>");
        Ok(Html(page("Sessions", &body)).into_response())
    })
    .await
}

fn who(r: &Role) -> (&'static str, &'static str) {
    match r {
        Role::User => ("user", "user"),
        Role::Assistant => ("assistant", "assistant"),
        Role::ToolSummary => ("tool", "tool"),
    }
}

fn turn_html(t: &Turn) -> String {
    let (class, name) = who(&t.role);
    format!(
        "<div class=\"turn {class}\"><span class=\"who\">{name} · {} · {}</span>{}</div>",
        esc(&t.id),
        t.ts.strftime("%Y-%m-%d %H:%M"),
        esc(&t.text)
    )
}

#[derive(Deserialize)]
pub struct ViewQuery {
    all: Option<String>,
}

pub async fn view(
    State(state): Shared,
    Path(id): Path<String>,
    Query(v): Query<ViewQuery>,
) -> Response {
    let Ok(id) = SessionId::parse(&id) else {
        return not_found();
    };
    let all = v.all.as_deref() == Some("1");
    with_store(&state.clone(), move |st| {
        let Some((s, turns)) = st.session(&id)? else {
            return Ok(not_found());
        };
        let mut body = format!("<h1>{}{}</h1>", title(&s), badges(&s));
        body.push_str(&format!(
            "<p class=\"meta\">{} · {} · {} turns · {}</p>",
            esc(s.id.as_str()),
            s.started.strftime("%Y-%m-%d %H:%M"),
            s.turns,
            esc(s.folder.as_deref().unwrap_or(""))
        ));
        let next = if s.private { "0" } else { "1" };
        let label = if s.private { "Allow suggestions" } else { "Mark private (never suggested)" };
        body.push_str(&format!(
            "<form method=\"post\" action=\"/sessions/{}/private\" class=\"inline\">{}<input type=\"hidden\" name=\"private\" value=\"{next}\"><button class=\"secondary\">{label}</button></form> ",
            url(s.id.as_str()),
            csrf_field(&state.csrf)
        ));
        body.push_str(&format!(
            "<a href=\"/export?sessions={}\">Export…</a> · ",
            url(s.id.as_str())
        ));
        if all {
            body.push_str(&format!("<a href=\"/sessions/{}\">Main thread only</a>", url(s.id.as_str())));
        } else {
            body.push_str(&format!("<a href=\"/sessions/{}?all=1\">Show subagent turns</a>", url(s.id.as_str())));
        }
        for t in main_thread(&turns, s.leaf.as_deref()) {
            body.push_str(&turn_html(t));
        }
        if all {
            body.push_str("<h2>Subagent turns</h2>");
            let mut side: Vec<&Turn> = turns.iter().filter(|t| t.sidechain).collect();
            side.sort_by_key(|t| t.ts);
            for t in side {
                body.push_str(&turn_html(t));
            }
        }
        Ok(Html(page(s.title.as_deref().unwrap_or("untitled"), &body)).into_response())
    })
    .await
}

#[derive(Deserialize)]
pub struct PrivateForm {
    #[serde(default)]
    csrf: String,
    private: String,
}

pub async fn set_private(
    State(state): Shared,
    Path(id): Path<String>,
    Form(f): Form<PrivateForm>,
) -> Response {
    if !crate::guard::check_csrf(&state, &f.csrf) {
        return forbidden_csrf();
    }
    let Ok(id) = SessionId::parse(&id) else {
        return not_found();
    };
    let private = f.private == "1";
    with_store(&state, move |st| {
        if !st.set_private(&id, private)? {
            return Ok(not_found());
        }
        Ok(redirect(&format!("/sessions/{}", url(id.as_str()))))
    })
    .await
}
