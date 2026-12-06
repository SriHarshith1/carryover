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
    clean(raw, "cc", "sha256:abc", &Redactor::builtin())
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
    assert_eq!(s.started.timestamp(), 0);
    assert_eq!(s.ended.timestamp(), 0);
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
