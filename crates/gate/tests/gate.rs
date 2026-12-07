mod common;

use carryover_clean::Redactor;
use carryover_format::{Request, RequestStatus};
use carryover_gate::{Fetch, Gate, GateError, PackOptions};
use common::{fixture, id};
use jiff::Timestamp;

const CLIENT: &str = "a";

fn gate(st: &carryover_store::Store) -> Gate<'_> {
    Gate::new(st, Redactor::builtin())
}

fn backdated(id: &str, minutes: i64) -> Request {
    Request {
        id: id.into(),
        client: "test".into(),
        reason: "r".into(),
        query: "q".into(),
        sessions: vec![],
        status: RequestStatus::Pending,
        created: Timestamp::now() - jiff::SignedDuration::from_mins(minutes),
        decided: None,
        sent_hash: None,
    }
}

#[test]
fn request_context_returns_only_an_id() {
    let f = fixture();
    let g = gate(&f.store);
    let rid = g
        .request_context("gemini-cli", "zebra", "need context")
        .unwrap();
    assert!(rid.starts_with("r_") && rid.len() == 18, "{rid}");
    assert!(rid[2..].bytes().all(|b| b.is_ascii_hexdigit()));
    let r = f.store.request(&rid).unwrap().unwrap();
    assert_eq!(r.status, RequestStatus::Pending);
    assert_eq!(r.client, "gemini-cli");
    assert!(!r.sessions.is_empty() && r.sessions.len() <= 3);
    let log = f.store.audit_log(10).unwrap();
    assert_eq!(log[0].event, "created");
    assert_eq!(
        log[0].detail,
        format!("client=gemini-cli suggested={}", r.sessions.len())
    );
}

#[test]
fn suggestions_skip_private() {
    let f = fixture();
    f.store.set_private(&id("aaa"), true).unwrap();
    let got = gate(&f.store).suggest("zebra").unwrap();
    assert!(!got.contains(&id("aaa")), "{got:?}");
    assert_eq!(got.len(), 2);
}

#[test]
fn sixth_pending_request_is_refused() {
    let f = fixture();
    let g = gate(&f.store);
    for _ in 0..5 {
        g.request_context("a", "zebra", "r").unwrap();
    }
    assert!(matches!(
        g.request_context("a", "zebra", "r"),
        Err(GateError::TooManyPending)
    ));
    g.request_context("b", "zebra", "r").unwrap();
}

#[test]
fn long_query_is_refused() {
    let f = fixture();
    let g = gate(&f.store);
    assert!(matches!(
        g.request_context("a", &"x".repeat(501), "r"),
        Err(GateError::TooLong)
    ));
    assert!(matches!(
        g.request_context("a", "q", &"x".repeat(501)),
        Err(GateError::TooLong)
    ));
    g.request_context("a", &"x".repeat(500), "r").unwrap();
}

#[test]
fn approve_rejects_four_sessions() {
    let f = fixture();
    let g = gate(&f.store);
    let rid = g.request_context("a", "zebra", "r").unwrap();
    let four = [id("aaa"), id("bbb"), id("ccc"), id("ddd")];
    assert!(matches!(
        g.approve(&rid, &four, PackOptions::default(), "sha256:x"),
        Err(GateError::TooMany)
    ));
    assert!(matches!(
        g.preview(&[], PackOptions::default()),
        Err(GateError::Empty)
    ));
    assert_eq!(
        f.store.request(&rid).unwrap().unwrap().status,
        RequestStatus::Pending
    );
}

#[test]
fn approve_then_fetch_returns_preview_text() {
    let f = fixture();
    let g = gate(&f.store);
    let rid = g.request_context("a", "zebra", "r").unwrap();
    let ids = [id("aaa"), id("bbb")];
    let p = g.preview(&ids, PackOptions::default()).unwrap();
    g.approve(&rid, &ids, PackOptions::default(), &p.hash)
        .unwrap();
    match g.get_approved(&rid, CLIENT).unwrap() {
        Fetch::Approved(text) => assert_eq!(text, p.text),
        other => panic!("{other:?}"),
    }
    let log = f.store.audit_log(10).unwrap();
    let hex = p.hash.trim_start_matches("sha256:");
    assert_eq!(log[0].event, "sent");
    assert_eq!(
        log[0].detail,
        format!("sha256={hex} bytes={}", p.text.len())
    );
    assert_eq!(log[1].event, "approved");
    assert_eq!(
        log[1].detail,
        format!("sessions=cc:aaa,cc:bbb sha256={hex} bytes={}", p.text.len())
    );
    let r = f.store.request(&rid).unwrap().unwrap();
    assert_eq!(r.sent_hash.as_deref(), Some(p.hash.as_str()));
}

#[test]
fn approve_refuses_wrong_seen_hash() {
    let f = fixture();
    let g = gate(&f.store);
    let rid = g.request_context("a", "zebra", "r").unwrap();
    assert!(matches!(
        g.approve(&rid, &[id("aaa")], PackOptions::default(), "sha256:old"),
        Err(GateError::Changed)
    ));
    assert_eq!(f.store.request_content(&rid).unwrap(), None);
    assert!(matches!(
        g.get_approved(&rid, CLIENT).unwrap(),
        Fetch::Pending
    ));
}

#[test]
fn approve_after_expiry_is_refused() {
    let f = fixture();
    let g = gate(&f.store);
    f.store.insert_request(&backdated("r_old", 11)).unwrap();
    let p = g.preview(&[id("aaa")], PackOptions::default()).unwrap();
    assert!(matches!(
        g.approve("r_old", &[id("aaa")], PackOptions::default(), &p.hash),
        Err(GateError::NotPending)
    ));
    assert!(matches!(
        g.get_approved("r_old", "test").unwrap(),
        Fetch::Expired
    ));
}

#[test]
fn fetch_after_fetch_ttl_is_expired() {
    let f = fixture();
    let g = gate(&f.store);
    f.store.insert_request(&backdated("r_1", 1)).unwrap();
    f.store
        .decide(
            "r_1",
            RequestStatus::Approved,
            &[id("aaa")],
            Some("TEXT"),
            Some("sha256:x"),
            Timestamp::now() - jiff::SignedDuration::from_mins(11),
        )
        .unwrap();
    assert!(matches!(
        g.get_approved("r_1", "test").unwrap(),
        Fetch::Expired
    ));
    assert_eq!(f.store.request_content("r_1").unwrap(), None);
}

#[test]
fn missing_session_file_blocks() {
    let f = fixture();
    let g = gate(&f.store);
    let rid = g.request_context("a", "zebra", "r").unwrap();
    let p = g.preview(&[id("aaa")], PackOptions::default()).unwrap();
    std::fs::remove_file(f.store.root().join("sessions/cc_aaa.jsonl")).unwrap();
    assert!(matches!(
        g.approve(&rid, &[id("aaa")], PackOptions::default(), &p.hash),
        Err(GateError::Store(_))
    ));
    assert_eq!(
        f.store.request(&rid).unwrap().unwrap().status,
        RequestStatus::Blocked
    );
    let log = f.store.audit_log(1).unwrap();
    assert_eq!(
        (log[0].event.as_str(), log[0].detail.as_str()),
        ("blocked", "error=store")
    );
    assert!(matches!(
        g.get_approved(&rid, CLIENT).unwrap(),
        Fetch::Blocked
    ));
}

#[test]
fn blocked_request_fetches_blocked() {
    let f = fixture();
    let g = gate(&f.store);
    let rid = g.request_context("a", "zebra", "r").unwrap();
    g.block(&rid).unwrap();
    assert!(matches!(
        g.get_approved(&rid, CLIENT).unwrap(),
        Fetch::Blocked
    ));
    let log = f.store.audit_log(1).unwrap();
    assert_eq!(
        (log[0].event.as_str(), log[0].detail.as_str()),
        ("blocked", "by=user")
    );
    assert!(matches!(g.block(&rid), Err(GateError::NotPending)));
}

#[test]
fn unknown_request_id() {
    let f = fixture();
    let g = gate(&f.store);
    assert!(matches!(
        g.get_approved("r_nope", CLIENT),
        Err(GateError::UnknownRequest)
    ));
    assert!(matches!(g.block("r_nope"), Err(GateError::UnknownRequest)));
}

#[test]
fn unknown_session_is_refused() {
    let f = fixture();
    let g = gate(&f.store);
    assert!(matches!(
        g.preview(&[id("zzz")], PackOptions::default()),
        Err(GateError::UnknownSession(_))
    ));
}

#[test]
fn paste_preview_refuses_changed_hash() {
    let f = fixture();
    assert!(matches!(
        gate(&f.store).paste_preview(&[id("bbb")], PackOptions::default(), "sha256:old"),
        Err(GateError::Changed)
    ));
}

#[test]
fn audit_never_holds_text() {
    let f = fixture();
    let g = gate(&f.store);
    let rid = g
        .request_context("a", "zebra secretquery", "secretreason")
        .unwrap();
    let ids = [id("aaa"), id("ccc")];
    let p = g.preview(&ids, PackOptions::default()).unwrap();
    g.approve(&rid, &ids, PackOptions::default(), &p.hash)
        .unwrap();
    g.get_approved(&rid, CLIENT).unwrap();
    let rid2 = g.request_context("a", "zebra", "r").unwrap();
    g.block(&rid2).unwrap();
    for e in f.store.audit_log(100).unwrap() {
        for word in [
            "alpha",
            "gamma",
            "zebra",
            "secretquery",
            "secretreason",
            "reply",
            "ran",
        ] {
            assert!(!e.detail.contains(word), "{word} in {e:?}");
        }
    }
}

#[test]
fn sanitize_client_names() {
    use carryover_gate::sanitize_client;
    assert_eq!(sanitize_client("gemini-cli 1.0"), "gemini-cli1.0");
    assert_eq!(sanitize_client("<script>"), "script");
    assert_eq!(sanitize_client(""), "unknown");
    assert_eq!(sanitize_client(&"a".repeat(100)).len(), 64);
}

#[test]
fn paste_preview_writes_nothing() {
    let f = fixture();
    let g = gate(&f.store);
    let p0 = g.preview(&[id("bbb")], PackOptions::default()).unwrap();
    let p = g
        .paste_preview(&[id("bbb")], PackOptions::default(), &p0.hash)
        .unwrap();
    assert_eq!(f.store.requests(None, 10).unwrap().len(), 0);
    assert_eq!(f.store.audit_log(10).unwrap().len(), 0);
    g.record_paste(&[id("bbb")], &p).unwrap();
    let reqs = f.store.requests(None, 10).unwrap();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].client, "paste");
    assert_eq!(reqs[0].status, RequestStatus::Approved);
    let log = f.store.audit_log(10).unwrap();
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].event, "paste");
    // An old paste row (decided past FETCH_TTL), then sweep.
    f.store
        .decide(
            &{
                let mut r = backdated("r_tmp", 0);
                r.client = "paste".into();
                f.store.insert_request(&r).unwrap();
                r.id
            },
            RequestStatus::Approved,
            &[id("bbb")],
            None,
            Some("sha256:x"),
            Timestamp::now() - jiff::SignedDuration::from_hours(48),
        )
        .unwrap();
    g.sweep().unwrap();
    assert!(
        !f.store
            .audit_log(10)
            .unwrap()
            .iter()
            .any(|e| e.event == "expired"),
        "paste rows must not get expired lines"
    );
}

#[test]
fn get_approved_is_bound_to_client() {
    let f = fixture();
    let g = gate(&f.store);
    let rid = g.request_context("codex", "zebra", "r").unwrap();
    let ids = [id("aaa")];
    let p = g.preview(&ids, PackOptions::default()).unwrap();
    g.approve(&rid, &ids, PackOptions::default(), &p.hash)
        .unwrap();
    assert!(matches!(
        g.get_approved(&rid, "claude-code"),
        Err(GateError::UnknownRequest)
    ));
    assert!(matches!(
        g.get_approved(&rid, "codex").unwrap(),
        Fetch::Approved(_)
    ));
}

#[test]
fn reserved_client_names() {
    use carryover_gate::sanitize_client;
    assert_eq!(sanitize_client("paste"), "unknown");
    assert_eq!(sanitize_client("PASTE"), "unknown");
    assert_eq!(sanitize_client(""), "unknown");
    assert_eq!(sanitize_client("codex"), "codex");
}
