use carryover_adapters::{ClaudeCode, RawSession, SourceAdapter};
use carryover_clean::{Redactor, clean};
use carryover_format::{Role, Session, SessionStatus, Turn};
use std::path::PathBuf;

const BASIC: &str = "11111111-1111-1111-1111-111111111111";

fn raw_of(id: &str) -> RawSession {
    let a = ClaudeCode {
        root: PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../adapters/tests/fixtures/claude_code"
        )),
    };
    let d = a.discover().unwrap();
    let s = d.sessions.iter().find(|s| s.source_id == id).unwrap();
    a.read(s).unwrap()
}

fn run(raw: &RawSession) -> (Session, Vec<Turn>) {
    clean(raw, "claude-code", "cc", "sha256:abc", &Redactor::builtin())
}

fn turns_of(name: &str) -> Vec<Turn> {
    let id = match name {
        "basic" => BASIC,
        _ => panic!(),
    };
    run(&raw_of(id)).1
}

fn uid(n: u32) -> String {
    format!("11111111-0000-4000-8000-{n:012}")
}

#[test]
fn basic_session_turns_snapshot() {
    insta::assert_yaml_snapshot!(turns_of("basic"));
}

#[test]
fn thinking_is_dropped() {
    for t in turns_of("basic") {
        assert!(!t.text.contains("diskutil. "), "{}", t.text);
        assert!(!t.text.contains("The user wants disk size"));
    }
}

#[test]
fn tool_use_becomes_one_summary_line() {
    let turns = turns_of("basic");
    let t = turns.iter().find(|t| t.id == uid(4)).unwrap();
    assert_eq!(t.role, Role::ToolSummary);
    assert_eq!(t.text, "ran `Bash`: `diskutil info /`");
}

#[test]
fn tool_results_make_no_turns_unless_error() {
    let turns = turns_of("basic");
    assert!(!turns.iter().any(|t| t.id == uid(5)));
    let e = turns.iter().find(|t| t.id == uid(7)).unwrap();
    assert_eq!(e.role, Role::ToolSummary);
    assert_eq!(e.text, "tool error: command not found: foo");
}

#[test]
fn same_message_id_merges_into_one_assistant_turn() {
    let turns = turns_of("basic");
    let a: Vec<_> = turns.iter().filter(|t| t.role == Role::Assistant).collect();
    assert_eq!(a.len(), 2);
    assert_eq!(a[0].id, uid(2));
    assert_eq!(a[0].text, "I will check the disk with diskutil.");
    assert_eq!(a[0].model.as_deref(), Some("claude-opus-5-5"));
    assert!(!turns.iter().any(|t| t.id == uid(3)));
}

#[test]
fn text_parts_join_with_blank_line() {
    use carryover_adapters::{RawKind, RawPart};
    let mut raw = raw_of(BASIC);
    let mut extra = raw.records[2].clone();
    extra.uuid = "x-extra".into();
    extra.parent = Some(uid(3));
    extra.parts = vec![RawPart::Text("second".into())];
    assert_eq!(extra.kind, RawKind::Assistant);
    raw.records.insert(3, extra);
    let (_, turns) = run(&raw);
    let t = turns.iter().find(|t| t.id == uid(2)).unwrap();
    assert_eq!(t.text, "I will check the disk with diskutil.\n\nsecond");
}

#[test]
fn parents_skip_dropped_records() {
    let turns = turns_of("basic");
    let last = turns.iter().find(|t| t.id == uid(9)).unwrap();
    assert_eq!(last.parent.as_deref(), Some(uid(7).as_str()));
    let first = &turns[0];
    assert_eq!(first.id, uid(1));
    assert_eq!(first.parent, None);
    // tool summary 04 hangs under the assistant turn 02 (record 03 is merged into it)
    let s = turns.iter().find(|t| t.id == uid(4)).unwrap();
    assert_eq!(s.parent.as_deref(), Some(uid(2).as_str()));
    // assistant 06 summary: record 05 (ok result) dropped, walks to summary 04
    let s6 = turns.iter().find(|t| t.id == uid(6)).unwrap();
    assert_eq!(s6.parent.as_deref(), Some(uid(4).as_str()));
}

#[test]
fn secret_in_user_text_is_redacted() {
    let turns = turns_of("basic");
    assert!(turns[0].text.contains("[REDACTED:api_key]"));
    assert!(!turns[0].text.contains("sk-test"));
}

#[test]
fn secret_in_title_folder_and_branch_is_redacted() {
    let mut raw = raw_of(BASIC);
    raw.title = Some("key sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123".to_string());
    for r in raw.records.iter_mut() {
        r.cwd = Some("/tmp/sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123".to_string());
        r.git_branch = Some("sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123".to_string());
    }
    let (s, _) = run(&raw);
    assert_eq!(s.title.as_deref(), Some("key [REDACTED:api_key]"));
    assert_eq!(s.folder.as_deref(), Some("/tmp/[REDACTED:api_key]"));
    assert_eq!(s.git_branch.as_deref(), Some("[REDACTED:api_key]"));
}

#[test]
fn session_meta() {
    let raw = raw_of(BASIC);
    let (s, turns) = run(&raw);
    assert_eq!(s.id.as_str(), format!("cc:{BASIC}"));
    assert_eq!(s.app, "claude-code");
    assert_eq!(s.title.as_deref(), Some("Disk check"));
    assert_eq!(s.models, vec!["claude-opus-5-5".to_string()]);
    assert_eq!(s.turns as usize, turns.len());
    let min = raw.records.iter().map(|r| r.ts).min().unwrap();
    let max = raw.records.iter().map(|r| r.ts).max().unwrap();
    assert_eq!((s.started, s.ended), (min, max));
    assert_eq!(s.folder.as_deref(), Some("/Users/test/proj"));
    assert_eq!(s.git_branch.as_deref(), Some("main"));
    assert_eq!(s.status, SessionStatus::Ok);
    assert!(!s.private);
    assert_eq!(s.source_hash, "sha256:abc");
    let leaf = s.leaf.unwrap();
    assert_eq!(leaf, uid(9));
    assert!(turns.iter().any(|t| t.id == leaf));
}

#[test]
fn status_partial_above_five_percent() {
    let mut raw = raw_of(BASIC);
    raw.total_lines = 100;
    raw.bad_lines = 5;
    assert_eq!(run(&raw).0.status, SessionStatus::Ok);
    raw.bad_lines = 6;
    assert_eq!(run(&raw).0.status, SessionStatus::Partial);
}

#[test]
fn empty_session_uses_epoch() {
    let mut raw = raw_of(BASIC);
    raw.records.clear();
    let (s, turns) = run(&raw);
    assert!(turns.is_empty());
    assert_eq!(s.turns, 0);
    assert_eq!(s.started.as_second(), 0);
    assert_eq!(s.ended.as_second(), 0);
    assert_eq!(s.leaf, None);
}

#[test]
fn long_tool_arg_is_cut() {
    use carryover_adapters::RawPart;
    let mut raw = raw_of(BASIC);
    raw.records[3].parts = vec![RawPart::ToolUse {
        name: "Read".into(),
        input: serde_json::json!({"file_path": "a".repeat(200)}),
    }];
    let (_, turns) = run(&raw);
    let t = turns.iter().find(|t| t.id == uid(4)).unwrap();
    assert!(t.text.ends_with("…`"), "{}", t.text);
    assert!(t.text.chars().count() < 120);
}

#[test]
fn text_and_tool_use_in_separate_records_chain_without_fork() {
    use carryover_adapters::{RawKind, RawPart, RawRecord};
    use carryover_format::main_thread;
    use std::collections::HashMap;

    let ts = |s: i64| jiff::Timestamp::from_second(1_700_000_000 + s).unwrap();
    let rec = |uuid: &str, parent: Option<&str>, kind, mid: Option<&str>, parts, s| RawRecord {
        uuid: uuid.into(),
        parent: parent.map(String::from),
        ts: ts(s),
        kind,
        message_id: mid.map(String::from),
        model: Some("m".into()),
        cwd: None,
        git_branch: None,
        sidechain: false,
        parts,
    };
    let records = vec![
        rec(
            "U",
            None,
            RawKind::User,
            None,
            vec![RawPart::Text("hi".into())],
            0,
        ),
        rec(
            "A",
            Some("U"),
            RawKind::Assistant,
            Some("msg1"),
            vec![RawPart::Text("looking".into())],
            1,
        ),
        rec(
            "B",
            Some("A"),
            RawKind::Assistant,
            Some("msg1"),
            vec![RawPart::ToolUse {
                name: "Bash".into(),
                input: serde_json::json!({"command": "ls"}),
            }],
            2,
        ),
        rec(
            "C",
            Some("B"),
            RawKind::User,
            None,
            vec![RawPart::ToolResult {
                is_error: false,
                text: "ok".into(),
            }],
            3,
        ),
        rec(
            "D",
            Some("C"),
            RawKind::Assistant,
            Some("msg2"),
            vec![RawPart::Text("done".into())],
            4,
        ),
    ];
    let parents: HashMap<String, Option<String>> = records
        .iter()
        .map(|r| (r.uuid.clone(), r.parent.clone()))
        .collect();
    let raw = RawSession {
        source_id: "s".into(),
        records,
        parents,
        title: None,
        leaf: Some("D".into()),
        total_lines: 5,
        bad_lines: 0,
        unknown_types: 0,
    };
    let (s, turns) = run(&raw);
    let get = |id: &str| turns.iter().find(|t| t.id == id).unwrap();
    // summary id: record B's uuid
    assert_eq!(get("B").role, Role::ToolSummary);
    assert_eq!(get("B").parent.as_deref(), Some("A"));
    assert_eq!(get("D").parent.as_deref(), Some("B"));
    assert_eq!(s.leaf.as_deref(), Some("D"));
    let ids: Vec<_> = main_thread(&turns, s.leaf.as_deref())
        .iter()
        .map(|t| t.id.as_str())
        .collect();
    assert_eq!(ids, ["U", "A", "B", "D"]);
    // no fork: every turn has at most one child
    for t in &turns {
        assert!(
            turns
                .iter()
                .filter(|c| c.parent.as_deref() == Some(&t.id))
                .count()
                <= 1
        );
    }
}

#[test]
fn clean_sets_app_from_argument() {
    let raw = raw_of(BASIC);
    let (s, _) = clean(&raw, "test-app", "cc", "h", &Redactor::builtin());
    assert_eq!(s.app, "test-app");
}

#[test]
fn title_falls_back_to_first_user_prompt() {
    let mut raw = raw_of(BASIC);
    raw.title = None;
    let (s, _) = run(&raw);
    assert_eq!(
        s.title.as_deref(),
        Some("How much disk space do I have? 😀 నమస్కారం. My key is [REDACTED:api_key]")
    );
}

#[test]
fn fallback_title_is_first_line_cut_to_80_chars() {
    let mut raw = raw_of(BASIC);
    raw.title = None;
    let long = format!("{}\nsecond line", "a".repeat(100));
    let first_user = raw
        .records
        .iter_mut()
        .find(|r| r.kind == carryover_adapters::RawKind::User)
        .unwrap();
    first_user.parts = vec![carryover_adapters::RawPart::Text(long)];
    let (s, _) = run(&raw);
    assert_eq!(s.title, Some(format!("{}…", "a".repeat(80))));
}
