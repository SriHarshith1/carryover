use carryover_format::*;
use chrono::{DateTime, TimeZone, Utc};

fn ts(n: i64) -> DateTime<Utc> {
    Utc.timestamp_opt(1_700_000_000 + n, 0).unwrap()
}

fn turn(id: &str, parent: Option<&str>, t: i64, sidechain: bool) -> Turn {
    Turn {
        session: SessionId::new("cc", "s1"),
        id: id.to_string(),
        parent: parent.map(String::from),
        role: Role::User,
        model: None,
        ts: ts(t),
        text: format!("text {id}"),
        sidechain,
    }
}

fn ids(v: Vec<&Turn>) -> Vec<&str> {
    v.into_iter().map(|t| t.id.as_str()).collect()
}

fn tree() -> Vec<Turn> {
    vec![
        turn("a", None, 0, false),
        turn("b", Some("a"), 1, false),
        turn("c", Some("b"), 2, false),
        turn("x", Some("a"), 3, true),
    ]
}

#[test]
fn session_id_has_prefix_and_safe_file_stem() {
    let id = SessionId::new("cc", "abc-123");
    assert_eq!(id.as_str(), "cc:abc-123");
    assert_eq!(id.file_stem(), "cc_abc-123");
}

#[test]
fn turn_round_trips_as_json() {
    let mut t = turn("a", None, 0, false);
    t.role = Role::ToolSummary;
    t.model = Some("m".into());
    let s = serde_json::to_string(&t).unwrap();
    let back: Turn = serde_json::from_str(&s).unwrap();
    assert_eq!(t, back);
}

#[test]
fn role_serializes_snake_case() {
    assert_eq!(
        serde_json::to_string(&Role::ToolSummary).unwrap(),
        "\"tool_summary\""
    );
}

#[test]
fn rejects_unknown_format_version() {
    let m = Manifest {
        format_version: 2,
        created: ts(0),
        sources: vec![],
    };
    assert_eq!(
        check_version(&m),
        Err(FormatError::UnsupportedVersion {
            found: 2,
            supported: 1
        })
    );
    let ok = Manifest {
        format_version: FORMAT_VERSION,
        created: ts(0),
        sources: vec![],
    };
    assert_eq!(check_version(&ok), Ok(()));
}

#[test]
fn schema_names_every_type() {
    let s = json_schema().to_string();
    for name in [
        "Manifest",
        "SourceInfo",
        "Session",
        "SessionStatus",
        "Role",
        "Turn",
        "SourceRef",
        "FactStatus",
        "Fact",
        "RequestStatus",
        "Request",
        "AuditEvent",
    ] {
        assert!(s.contains(name), "missing {name}");
    }
}

#[test]
fn main_thread_follows_parents_from_leaf() {
    let turns = tree();
    assert_eq!(ids(main_thread(&turns, Some("c"))), ["a", "b", "c"]);
}

#[test]
fn main_thread_without_leaf_uses_latest_non_sidechain_turn() {
    let turns = tree();
    assert_eq!(ids(main_thread(&turns, None)), ["a", "b", "c"]);
}

#[test]
fn main_thread_unknown_leaf_falls_back() {
    let turns = tree();
    assert_eq!(ids(main_thread(&turns, Some("zzz"))), ["a", "b", "c"]);
}

#[test]
fn parse_accepts_store_ids() {
    let id = SessionId::parse("cc:c9c635f8-da12-4ed7-bd23-d5e628678188").unwrap();
    assert_eq!(id.as_str(), "cc:c9c635f8-da12-4ed7-bd23-d5e628678188");
}

#[test]
fn parse_rejects_paths() {
    let long = format!("cc:{}", "a".repeat(65));
    for bad in [
        "cc:../x",
        "cc:a/b",
        "../cc:a",
        "cc:",
        "CC:a",
        "cc:a b",
        "cc:a:b",
        ":a",
        "abcdefghi:a",
        long.as_str(),
    ] {
        assert_eq!(
            SessionId::parse(bad),
            Err(FormatError::BadSessionId),
            "{bad}"
        );
    }
}

#[test]
fn deserialize_rejects_bad_id() {
    assert!(serde_json::from_str::<SessionId>("\"cc:../x\"").is_err());
    let ok: SessionId = serde_json::from_str("\"cc:abc-1\"").unwrap();
    assert_eq!(ok.as_str(), "cc:abc-1");
}
