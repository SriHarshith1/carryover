#![allow(dead_code)]
use carryover_format::{Role, Session, SessionId, SessionStatus, Turn};
use carryover_store::Store;
use chrono::{DateTime, TimeZone, Utc};

pub fn ts(n: i64) -> DateTime<Utc> {
    Utc.timestamp_opt(1_764_900_000 + n, 0).unwrap()
}

pub fn session(id: &str, title: Option<&str>, turns: u32) -> Session {
    Session {
        id: SessionId::new("cc", id),
        app: "claude-code".into(),
        title: title.map(str::to_string),
        started: ts(0),
        ended: ts(100),
        folder: Some("~/proj".into()),
        git_branch: None,
        models: vec!["claude-opus-5-5".into()],
        turns,
        private: false,
        status: SessionStatus::Ok,
        source_hash: "sha256:x".into(),
        leaf: None,
    }
}

/// A chain of turns: t1 user, t2 assistant, t3 tool, then repeating.
pub fn chain(s: &Session, texts: &[&str]) -> Vec<Turn> {
    texts
        .iter()
        .enumerate()
        .map(|(i, text)| Turn {
            session: s.id.clone(),
            id: format!("t{}", i + 1),
            parent: (i > 0).then(|| format!("t{i}")),
            role: [Role::User, Role::Assistant, Role::ToolSummary][i % 3].clone(),
            model: None,
            ts: ts(i as i64 + 1),
            text: text.to_string(),
            sidechain: false,
        })
        .collect()
}

pub struct Fixture {
    pub _dir: tempfile::TempDir,
    pub store: Store,
}

/// Three sessions with distinct words: alpha (title "alpha talk"), beta, gamma.
pub fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("home")).unwrap();
    for (id, title, words) in [
        (
            "aaa",
            Some("alpha talk"),
            ["zebra alphaword one", "reply alphaword", "ran `ls`"],
        ),
        (
            "bbb",
            Some("beta talk"),
            ["zebra betaword two", "reply betaword", "ran `pwd`"],
        ),
        (
            "ccc",
            None,
            ["zebra gammaword three", "reply gammaword", "ran `cat`"],
        ),
    ] {
        let s = session(id, title, 3);
        let t = chain(&s, &words);
        store.upsert_session(&s, &t, 2).unwrap();
    }
    Fixture { _dir: dir, store }
}

pub fn id(s: &str) -> SessionId {
    SessionId::new("cc", s)
}
