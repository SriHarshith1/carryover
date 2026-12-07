use carryover_format::*;
use jiff::Timestamp;

fn ts(n: i64) -> Timestamp {
    Timestamp::from_second(1_700_000_000 + n).unwrap()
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
    let schema = json_schema();
    let s = schema.to_string();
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
        assert!(
            schema["definitions"][name].is_object(),
            "no definition object for {name}"
        );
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

/// Stores written with chrono must still load: every RFC 3339 shape it wrote,
/// and the offsets Claude Code transcripts use.
#[test]
fn old_timestamp_strings_still_parse() {
    for (raw, secs, nanos) in [
        ("2023-11-14T22:13:20Z", 1_700_000_000, 0),
        ("2023-11-14T22:13:20.123Z", 1_700_000_000, 123_000_000),
        ("2023-11-14T22:13:20.123456789Z", 1_700_000_000, 123_456_789),
        ("2023-11-14T22:13:20.000000000Z", 1_700_000_000, 0),
        ("2023-11-15T03:43:20+05:30", 1_700_000_000, 0),
    ] {
        let j = format!(
            r#"{{"session":"cc:s1","id":"a","parent":null,"role":"user","model":null,"ts":"{raw}","text":"t","sidechain":false}}"#
        );
        let t: Turn = serde_json::from_str(&j).unwrap_or_else(|e| panic!("{raw}: {e}"));
        let back = serde_json::to_value(&t).unwrap();
        let again: Turn = serde_json::from_value(back.clone()).unwrap();
        assert_eq!(again, t, "{raw} round trip");
        let s = back["ts"].as_str().unwrap();
        assert!(s.ends_with('Z'), "{s} must be UTC");
        let expect = format!(
            "2023-11-14T22:13:20{}Z",
            if nanos == 0 {
                String::new()
            } else {
                format!(".{}", format!("{nanos:09}").trim_end_matches('0'))
            }
        );
        assert_eq!(s, expect, "{raw} serializes as {s}");
        let _ = secs;
    }
}
