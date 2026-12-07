use carryover_format::{
    AuditEvent, Fact, FactStatus, Request, RequestStatus, Role, Session, SessionId, SessionStatus,
    SourceRef, Turn,
};
use carryover_store::Store;
use jiff::Timestamp;

fn ts(n: i64) -> Timestamp {
    Timestamp::from_second(1_700_000_000 + n).unwrap()
}

fn req(id: &str, client: &str, created: i64) -> Request {
    Request {
        id: id.into(),
        client: client.into(),
        reason: "why".into(),
        query: "what".into(),
        sessions: vec![SessionId::new("cc", "a")],
        status: RequestStatus::Pending,
        created: ts(created),
        decided: None,
        sent_hash: None,
    }
}

fn fact(id: &str, session: &str, status: FactStatus, created: i64) -> Fact {
    Fact {
        id: id.into(),
        text: format!("fact {id}"),
        kind: "preference".into(),
        status,
        supersedes: None,
        source: SourceRef {
            session: SessionId::new("cc", session),
            turn: "t1".into(),
        },
        created: ts(created),
    }
}

fn open(d: &tempfile::TempDir) -> Store {
    Store::open(&d.path().join("home")).unwrap()
}

#[test]
fn request_round_trip() {
    let d = tempfile::tempdir().unwrap();
    let st = open(&d);
    let r = req("r_1", "gemini-cli", 0);
    st.insert_request(&r).unwrap();
    assert_eq!(st.request("r_1").unwrap(), Some(r));
    assert_eq!(st.request("r_2").unwrap(), None);
}

#[test]
fn requests_filter_and_order() {
    let d = tempfile::tempdir().unwrap();
    let st = open(&d);
    st.insert_request(&req("r_old", "a", 0)).unwrap();
    st.insert_request(&req("r_new", "a", 10)).unwrap();
    st.insert_request(&req("r_mid", "a", 5)).unwrap();
    st.set_status("r_mid", RequestStatus::Pending, RequestStatus::Blocked)
        .unwrap();
    let all: Vec<String> = st
        .requests(None, 10)
        .unwrap()
        .into_iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(all, ["r_new", "r_mid", "r_old"]);
    let pending: Vec<String> = st
        .requests(Some(RequestStatus::Pending), 10)
        .unwrap()
        .into_iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(pending, ["r_new", "r_old"]);
    assert_eq!(st.requests(None, 1).unwrap().len(), 1);
}

#[test]
fn decide_only_once() {
    let d = tempfile::tempdir().unwrap();
    let st = open(&d);
    st.insert_request(&req("r_1", "a", 0)).unwrap();
    let ids = [SessionId::new("cc", "b")];
    assert!(
        st.decide(
            "r_1",
            RequestStatus::Approved,
            &ids,
            Some("TEXT"),
            Some("sha256:x"),
            ts(5)
        )
        .unwrap()
    );
    assert!(
        !st.decide("r_1", RequestStatus::Blocked, &[], None, None, ts(6))
            .unwrap()
    );
    let r = st.request("r_1").unwrap().unwrap();
    assert_eq!(r.status, RequestStatus::Approved);
    assert_eq!(r.sessions, ids);
    assert_eq!(r.decided, Some(ts(5)));
    assert_eq!(r.sent_hash.as_deref(), Some("sha256:x"));
    assert_eq!(st.request_content("r_1").unwrap().as_deref(), Some("TEXT"));
}

#[test]
fn blocked_clears_content() {
    let d = tempfile::tempdir().unwrap();
    let st = open(&d);
    st.insert_request(&req("r_1", "a", 0)).unwrap();
    st.decide(
        "r_1",
        RequestStatus::Approved,
        &[],
        Some("TEXT"),
        None,
        ts(1),
    )
    .unwrap();
    assert!(
        st.set_status("r_1", RequestStatus::Approved, RequestStatus::Blocked)
            .unwrap()
    );
    assert_eq!(st.request_content("r_1").unwrap(), None);
    assert_eq!(
        st.request("r_1").unwrap().unwrap().status,
        RequestStatus::Blocked
    );
}

#[test]
fn pending_count_per_client() {
    let d = tempfile::tempdir().unwrap();
    let st = open(&d);
    st.insert_request(&req("r_1", "a", 0)).unwrap();
    st.insert_request(&req("r_2", "a", 1)).unwrap();
    st.insert_request(&req("r_3", "b", 2)).unwrap();
    st.set_status("r_2", RequestStatus::Pending, RequestStatus::Expired)
        .unwrap();
    assert_eq!(st.pending_count("a").unwrap(), 1);
    assert_eq!(st.pending_count("b").unwrap(), 1);
    assert_eq!(st.pending_count("c").unwrap(), 0);
}

#[test]
fn audit_newest_first() {
    let d = tempfile::tempdir().unwrap();
    let st = open(&d);
    for (i, e) in ["created", "approved", "sent"].iter().enumerate() {
        st.audit(&AuditEvent {
            ts: ts(i as i64),
            request: Some("r_1".into()),
            event: e.to_string(),
            detail: format!("n={i}"),
        })
        .unwrap();
    }
    let log = st.audit_log(2).unwrap();
    assert_eq!(log.len(), 2);
    assert_eq!(log[0].event, "sent");
    assert_eq!(log[1].event, "approved");
    assert_eq!(log[0].detail, "n=2");
}

#[test]
fn facts_for_filters_session_and_status() {
    let d = tempfile::tempdir().unwrap();
    let st = open(&d);
    st.insert_fact(&fact("f2", "a", FactStatus::Active, 2))
        .unwrap();
    st.insert_fact(&fact("f1", "a", FactStatus::Active, 1))
        .unwrap();
    st.insert_fact(&fact("f3", "a", FactStatus::Superseded, 3))
        .unwrap();
    st.insert_fact(&fact("f4", "b", FactStatus::Active, 4))
        .unwrap();
    let got: Vec<String> = st
        .facts_for(&[SessionId::new("cc", "a")])
        .unwrap()
        .into_iter()
        .map(|f| f.id)
        .collect();
    assert_eq!(got, ["f1", "f2"]);
    assert!(st.facts_for(&[]).unwrap().is_empty());
}

#[test]
fn two_stores_share_requests() {
    let d = tempfile::tempdir().unwrap();
    let a = open(&d);
    let b = open(&d);
    a.insert_request(&req("r_1", "a", 0)).unwrap();
    assert!(b.request("r_1").unwrap().is_some());
    b.set_status("r_1", RequestStatus::Pending, RequestStatus::Blocked)
        .unwrap();
    assert_eq!(
        a.request("r_1").unwrap().unwrap().status,
        RequestStatus::Blocked
    );
}

fn put_session(st: &mut Store, id: &str, hash: &str) -> SessionId {
    let s = Session {
        id: SessionId::new("cc", id),
        app: "claude-code".into(),
        title: None,
        started: ts(0),
        ended: ts(10),
        folder: None,
        git_branch: None,
        models: vec![],
        turns: 1,
        private: false,
        status: SessionStatus::Ok,
        source_hash: hash.into(),
        leaf: None,
    };
    let t = Turn {
        session: s.id.clone(),
        id: "t1".into(),
        parent: None,
        role: Role::User,
        model: None,
        ts: ts(1),
        text: "synthetic".into(),
        sidechain: false,
    };
    st.upsert_session(&s, &[t], 2).unwrap();
    s.id
}

fn facts_file(d: &tempfile::TempDir) -> Vec<Fact> {
    std::fs::read_to_string(d.path().join("home/facts.jsonl"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[test]
fn apply_inserts_and_clears_pending() {
    let d = tempfile::tempdir().unwrap();
    let mut st = open(&d);
    let id = put_session(&mut st, "a", "sha256:a1");
    let new = [
        fact("f_1", "a", FactStatus::Active, 20),
        fact("f_2", "a", FactStatus::Active, 21),
    ];
    let ap = st.apply_facts(&id, "sha256:a1", &new, None).unwrap();
    assert_eq!((ap.inserted, ap.superseded, ap.cleared), (2, 0, true));
    assert!(!st.facts_pending().unwrap().contains(&id));
    assert_eq!(st.facts_for(std::slice::from_ref(&id)).unwrap().len(), 2);
}

#[test]
fn apply_marks_superseded() {
    let d = tempfile::tempdir().unwrap();
    let mut st = open(&d);
    let a = put_session(&mut st, "a", "sha256:a1");
    let b = put_session(&mut st, "b", "sha256:b1");
    st.apply_facts(
        &a,
        "sha256:a1",
        &[fact("f_old", "a", FactStatus::Active, 20)],
        None,
    )
    .unwrap();
    let mut newer = fact("f_new", "b", FactStatus::Active, 30);
    newer.supersedes = Some("f_old".into());
    let ap = st.apply_facts(&b, "sha256:b1", &[newer], None).unwrap();
    assert_eq!(ap.superseded, 1);
    assert!(st.facts_for(std::slice::from_ref(&a)).unwrap().is_empty());
    let file = facts_file(&d);
    let old = file.iter().find(|f| f.id == "f_old").unwrap();
    assert_eq!(old.status, FactStatus::Superseded);
}

#[test]
fn apply_keeps_pending_when_hash_changed() {
    let d = tempfile::tempdir().unwrap();
    let mut st = open(&d);
    let id = put_session(&mut st, "a", "sha256:a1");
    let ap = st
        .apply_facts(
            &id,
            "sha256:stale",
            &[fact("f_1", "a", FactStatus::Active, 20)],
            None,
        )
        .unwrap();
    assert_eq!((ap.inserted, ap.cleared), (1, false));
    assert!(st.facts_pending().unwrap().contains(&id));
}

#[test]
fn facts_file_lists_all_facts_in_order() {
    let d = tempfile::tempdir().unwrap();
    let mut st = open(&d);
    let a = put_session(&mut st, "a", "sha256:a1");
    st.apply_facts(
        &a,
        "sha256:a1",
        &[fact("f_2", "a", FactStatus::Active, 22)],
        None,
    )
    .unwrap();
    st.apply_facts(
        &a,
        "sha256:a1",
        &[
            fact("f_1", "a", FactStatus::Active, 21),
            fact("f_3", "a", FactStatus::Active, 23),
        ],
        None,
    )
    .unwrap();
    let ids: Vec<String> = facts_file(&d).into_iter().map(|f| f.id).collect();
    assert_eq!(ids, ["f_1", "f_2", "f_3"]);
}

#[test]
fn active_facts_newest_first_with_limit() {
    let d = tempfile::tempdir().unwrap();
    let mut st = open(&d);
    let a = put_session(&mut st, "a", "sha256:a1");
    st.apply_facts(
        &a,
        "sha256:a1",
        &[
            fact("f_1", "a", FactStatus::Active, 21),
            fact("f_2", "a", FactStatus::Active, 22),
            fact("f_3", "a", FactStatus::Active, 23),
            fact("f_4", "a", FactStatus::Superseded, 24),
        ],
        None,
    )
    .unwrap();
    let ids: Vec<String> = st
        .active_facts(2)
        .unwrap()
        .into_iter()
        .map(|f| f.id)
        .collect();
    assert_eq!(ids, ["f_3", "f_2"]);
    let mine: Vec<String> = st
        .session_facts(&a)
        .unwrap()
        .into_iter()
        .map(|f| f.id)
        .collect();
    assert_eq!(mine, ["f_1", "f_2", "f_3"]);
}

/// The SQL sort key keeps chrono's fixed 9-digit shape, so rows written
/// before and after the switch sort together.
#[test]
fn stamp_column_keeps_fixed_nanos_shape() {
    let d = tempfile::tempdir().unwrap();
    let st = open(&d);
    st.insert_fact(&fact("f_1", "a", FactStatus::Active, 0))
        .unwrap();
    let db = rusqlite::Connection::open(d.path().join("home/index.sqlite")).unwrap();
    let created: String = db
        .query_row("SELECT created FROM facts WHERE id = 'f_1'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(created, "2023-11-14T22:13:20.000000000Z");
}

#[test]
fn set_status_is_conditional() {
    let dir = tempfile::tempdir().unwrap();
    let st = Store::open(dir.path()).unwrap();
    st.insert_request(&req("r_c", "x", 0)).unwrap();
    assert!(
        !st.set_status("r_c", RequestStatus::Approved, RequestStatus::Expired)
            .unwrap()
    );
    assert_eq!(
        st.request("r_c").unwrap().unwrap().status,
        RequestStatus::Pending
    );
    assert!(
        st.set_status("r_c", RequestStatus::Pending, RequestStatus::Expired)
            .unwrap()
    );
    assert_eq!(
        st.request("r_c").unwrap().unwrap().status,
        RequestStatus::Expired
    );
}
