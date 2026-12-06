use carryover_format::{
    AuditEvent, Fact, FactStatus, Request, RequestStatus, SessionId, SourceRef,
};
use carryover_store::Store;
use chrono::{DateTime, TimeZone, Utc};

fn ts(n: i64) -> DateTime<Utc> {
    Utc.timestamp_opt(1_700_000_000 + n, 0).unwrap()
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
    st.set_status("r_mid", RequestStatus::Blocked).unwrap();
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
    st.set_status("r_1", RequestStatus::Blocked).unwrap();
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
    st.set_status("r_2", RequestStatus::Expired).unwrap();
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
    b.set_status("r_1", RequestStatus::Blocked).unwrap();
    assert_eq!(
        a.request("r_1").unwrap().unwrap().status,
        RequestStatus::Blocked
    );
}
