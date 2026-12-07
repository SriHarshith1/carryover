#![allow(dead_code)]
use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use carryover_format::{Role, Session, SessionId, SessionStatus, Turn};
use carryover_store::Store;
use carryover_ui::{AppState, router};
use http_body_util::BodyExt;
use jiff::Timestamp;
use tower::ServiceExt;

pub const PORT: u16 = 7000;
pub const HOST: &str = "testlabel0000000.localhost:7000";
pub const TOKEN: &str = "tok123";
pub const CSRF: &str = "csrf456";

pub struct Ui {
    pub _dir: tempfile::TempDir,
    pub state: AppState,
}

impl Ui {
    pub fn app(&self) -> Router {
        router(self.state.clone())
    }
    pub fn store(&self) -> Store {
        Store::open(&self.state.home).unwrap()
    }
}

pub fn session(id: &str, title: &str, texts: &[&str]) -> (Session, Vec<Turn>) {
    let s = Session {
        id: SessionId::new("cc", id),
        app: "claude-code".into(),
        title: Some(title.into()),
        started: Timestamp::from_second(1_764_900_000).unwrap(),
        ended: Timestamp::from_second(1_764_900_100).unwrap(),
        folder: Some("~/proj".into()),
        git_branch: None,
        models: vec![],
        turns: texts.len() as u32,
        private: false,
        status: SessionStatus::Ok,
        source_hash: format!("h-{}", texts.len()),
        leaf: None,
    };
    let turns = texts
        .iter()
        .enumerate()
        .map(|(i, t)| Turn {
            session: s.id.clone(),
            id: format!("t{}", i + 1),
            parent: (i > 0).then(|| format!("t{i}")),
            role: if i % 2 == 0 {
                Role::User
            } else {
                Role::Assistant
            },
            model: None,
            ts: Timestamp::from_second(1_764_900_000 + i as i64).unwrap(),
            text: t.to_string(),
            sidechain: false,
        })
        .collect();
    (s, turns)
}

/// Two sessions: aaa (5 turns that all say "zebra"), bbb (hostile HTML).
pub fn ui() -> Ui {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let mut st = Store::open(&home).unwrap();
    let (s, t) = session(
        "aaa",
        "alpha talk",
        &[
            "zebra one",
            "zebra two",
            "zebra three",
            "zebra four",
            "zebra five",
        ],
    );
    st.upsert_session(&s, &t, 2).unwrap();
    let (s, t) = session(
        "bbb",
        "<b>bold title</b>",
        &[
            "<script>alert(1)</script>",
            "\"><img src=x onerror=alert(1)>",
        ],
    );
    st.upsert_session(&s, &t, 2).unwrap();
    Ui {
        _dir: dir,
        state: AppState::for_test(home, PORT, TOKEN, CSRF),
    }
}

pub struct Resp {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: String,
}

pub async fn send(app: Router, req: Request<Body>) -> Resp {
    let r = app.oneshot(req).await.unwrap();
    let status = r.status();
    let headers = r.headers().clone();
    let bytes = r.into_body().collect().await.unwrap().to_bytes();
    Resp {
        status,
        headers,
        body: String::from_utf8_lossy(&bytes).to_string(),
    }
}

pub fn get_req(path: &str) -> Request<Body> {
    Request::get(path)
        .header("host", HOST)
        .header("cookie", format!("carryover_auth={TOKEN}"))
        .body(Body::empty())
        .unwrap()
}

pub fn post_req(path: &str, form: &str) -> Request<Body> {
    Request::post(path)
        .header("host", HOST)
        .header("cookie", format!("carryover_auth={TOKEN}"))
        .header("origin", format!("http://{HOST}"))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Body::from(form.to_string()))
        .unwrap()
}

pub async fn get(u: &Ui, path: &str) -> Resp {
    send(u.app(), get_req(path)).await
}

pub async fn post(u: &Ui, path: &str, form: &str) -> Resp {
    send(u.app(), post_req(path, form)).await
}
