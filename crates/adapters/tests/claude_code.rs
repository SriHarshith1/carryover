use carryover_adapters::*;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/claude_code")
}

fn adapter() -> ClaudeCode {
    ClaudeCode { root: root() }
}

fn session(id: &str) -> SourceSession {
    let d = adapter().discover().unwrap();
    d.sessions
        .into_iter()
        .find(|s| s.source_id.starts_with(id))
        .unwrap()
}

#[test]
fn identity() {
    let a = adapter();
    assert_eq!(a.app(), "claude-code");
    assert_eq!(a.prefix(), "cc");
}

#[test]
fn discovers_safe_jsonl_files_only() {
    let d = adapter().discover().unwrap();
    let mut ids: Vec<_> = d.sessions.iter().map(|s| s.source_id.clone()).collect();
    ids.sort();
    assert_eq!(
        ids,
        vec![
            "11111111-1111-1111-1111-111111111111",
            "22222222-2222-2222-2222-222222222222",
            "33333333-3333-3333-3333-333333333333"
        ]
    );
    assert!(
        d.sessions
            .iter()
            .all(|s| s.hash.starts_with("sha256:") && s.hash.len() == 71)
    );
}

#[test]
fn skips_unsafe_file_names() {
    let d = adapter().discover().unwrap();
    assert!(
        !d.sessions
            .iter()
            .any(|s| s.source_id.contains("not a uuid"))
    );
    assert_eq!(d.skipped, 1);
}

#[test]
fn missing_root_is_empty() {
    let d = ClaudeCode {
        root: root().join("nope"),
    }
    .discover()
    .unwrap();
    assert!(d.sessions.is_empty());
}

#[test]
fn hash_changes_when_file_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("-p");
    fs::create_dir_all(&dir).unwrap();
    let src = root().join("-Users-test-proj/11111111-1111-1111-1111-111111111111.jsonl");
    let dst = dir.join("11111111-1111-1111-1111-111111111111.jsonl");
    fs::copy(&src, &dst).unwrap();
    let a = ClaudeCode {
        root: tmp.path().to_path_buf(),
    };
    let h1 = a.discover().unwrap().sessions[0].hash.clone();
    let mut f = fs::OpenOptions::new().append(true).open(&dst).unwrap();
    writeln!(f, "{{\"type\":\"mode\"}}").unwrap();
    let h2 = a.discover().unwrap().sessions[0].hash.clone();
    assert_ne!(h1, h2);
}

#[test]
fn source_session_handles_safe_and_unsafe() {
    let p = root().join("-Users-test-proj/not a uuid.jsonl");
    assert!(source_session(&p).unwrap().is_none());
    let p = root().join("-Users-test-proj/11111111-1111-1111-1111-111111111111.jsonl");
    let s = source_session(&p).unwrap().unwrap();
    assert_eq!(s.source_id, "11111111-1111-1111-1111-111111111111");
    assert_eq!(s.hash, session("1111").hash);
}

#[test]
fn reads_parts_and_drops_noise() {
    let raw = adapter().read(&session("1111")).unwrap();
    assert_eq!(raw.records.len(), 8);
    assert!(matches!(raw.records[0].kind, RawKind::User));
    assert!(matches!(raw.records[1].parts[0], RawPart::Thinking));
    assert_eq!(
        raw.records[1].message_id.as_deref(),
        Some("msg_01AAAAAAAAAAAAAAAAAAAAAA")
    );
    assert_eq!(raw.records[1].model.as_deref(), Some("claude-opus-5-5"));
    assert_eq!(raw.records[0].cwd.as_deref(), Some("/Users/test/proj"));
    assert_eq!(raw.records[0].git_branch.as_deref(), Some("main"));
    assert!(raw.records[0].parent.is_none());
    assert!(raw.records.iter().any(|r| {
        r.parts
            .iter()
            .any(|p| matches!(p, RawPart::ToolUse { name, .. } if name == "Bash"))
    }));
    assert!(
        raw.parents
            .contains_key("11111111-0000-4000-8000-000000000008")
    );
    assert_eq!(
        raw.parents["11111111-0000-4000-8000-000000000008"].as_deref(),
        Some("11111111-0000-4000-8000-000000000007")
    );
    assert_eq!(raw.title.as_deref(), Some("Disk check"));
    assert_eq!(
        raw.leaf.as_deref(),
        Some("11111111-0000-4000-8000-000000000009")
    );
}

#[test]
fn tool_results_parse() {
    let raw = adapter().read(&session("1111")).unwrap();
    let results: Vec<_> = raw
        .records
        .iter()
        .flat_map(|r| r.parts.iter())
        .filter_map(|p| match p {
            RawPart::ToolResult { is_error, text } => Some((*is_error, text.clone())),
            _ => None,
        })
        .collect();
    assert!(results.contains(&(false, "Disk size: 494 GB".to_string())));
    assert!(results.contains(&(true, "command not found: foo".to_string())));
}

#[test]
fn custom_title_wins_over_ai_title() {
    let raw = adapter().read(&session("2222")).unwrap();
    assert_eq!(raw.title.as_deref(), Some("My title"));
}

#[test]
fn reads_leaf_from_last_prompt() {
    let raw = adapter().read(&session("2222")).unwrap();
    assert_eq!(
        raw.leaf.as_deref(),
        Some("22222222-0000-4000-8000-000000000004")
    );
    assert_eq!(raw.records.iter().filter(|r| r.sidechain).count(), 3);
}

#[test]
fn counts_bad_lines_and_unknown_types() {
    let raw = adapter().read(&session("3333")).unwrap();
    assert_eq!(raw.total_lines, 43);
    assert_eq!(raw.bad_lines, 2);
    assert_eq!(raw.unknown_types, 1);
    assert_eq!(raw.records.len(), 34);
    assert!(
        raw.parents
            .contains_key("33333333-0000-4000-8000-000000000900")
    );
    assert!(
        raw.parents
            .contains_key("33333333-0000-4000-8000-000000000011")
    );
    assert!(raw.title.is_none() && raw.leaf.is_none());
}

#[test]
fn reads_20k_lines() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("abc.jsonl");
    let mut f = fs::File::create(&p).unwrap();
    for i in 0..20_000 {
        let (t, c) = if i % 2 == 0 {
            ("user", "\"hi\"".to_string())
        } else {
            (
                "assistant",
                "[{\"type\":\"text\",\"text\":\"yo\"}]".to_string(),
            )
        };
        let parent = if i == 0 {
            "null".to_string()
        } else {
            format!("\"u{}\"", i - 1)
        };
        writeln!(f, "{{\"type\":\"{t}\",\"uuid\":\"u{i}\",\"parentUuid\":{parent},\"timestamp\":\"2026-01-01T10:00:00.000Z\",\"message\":{{\"role\":\"{t}\",\"content\":{c}}}}}").unwrap();
    }
    drop(f);
    let s = source_session(&p).unwrap().unwrap();
    let raw = ClaudeCode {
        root: tmp.path().to_path_buf(),
    }
    .read(&s)
    .unwrap();
    assert_eq!(raw.records.len(), 20_000);
    assert_eq!(raw.total_lines, 20_000);
}

#[test]
fn user_content_as_plain_string_becomes_one_text_part() {
    let raw = adapter().read(&session("1111")).unwrap();
    assert_eq!(raw.records[0].parts.len(), 1);
    assert!(matches!(&raw.records[0].parts[0], RawPart::Text(t) if t.starts_with("How much disk")));
}

#[test]
fn tool_result_array_content_joins_text() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("abc.jsonl");
    fs::write(&p, "{\"type\":\"user\",\"uuid\":\"a\",\"parentUuid\":null,\"timestamp\":\"2026-01-01T10:00:00Z\",\"message\":{\"content\":[{\"type\":\"tool_result\",\"content\":[{\"type\":\"text\",\"text\":\"x\"},{\"type\":\"text\",\"text\":\"y\"}]}]}}\n").unwrap();
    let s = source_session(&p).unwrap().unwrap();
    let raw = ClaudeCode {
        root: tmp.path().to_path_buf(),
    }
    .read(&s)
    .unwrap();
    assert!(
        matches!(&raw.records[0].parts[0], RawPart::ToolResult { is_error: false, text } if text == "x\ny")
    );
}

#[test]
fn unreadable_file_is_skipped_in_discovery() {
    if !carryover_format::testutil::perms_enforced() {
        return; // root ignores 0o000
    }
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("-Users-test-proj");
    fs::create_dir_all(&dir).unwrap();
    for e in fs::read_dir(root().join("-Users-test-proj")).unwrap() {
        let e = e.unwrap();
        fs::copy(e.path(), dir.join(e.file_name())).unwrap();
    }
    let bad = dir.join("11111111-1111-1111-1111-111111111111.jsonl");
    fs::set_permissions(&bad, fs::Permissions::from_mode(0o000)).unwrap();
    let d = ClaudeCode {
        root: tmp.path().to_path_buf(),
    }
    .discover();
    fs::set_permissions(&bad, fs::Permissions::from_mode(0o644)).unwrap();
    let d = d.unwrap();
    assert_eq!(d.sessions.len(), 2);
    assert_eq!(d.skipped, 2); // unsafe name + unreadable
    assert_eq!(
        d.unreadable,
        vec!["11111111-1111-1111-1111-111111111111".to_string()]
    );
}

#[test]
fn unreadable_project_folder_is_skipped_not_fatal() {
    if !carryover_format::testutil::perms_enforced() {
        return; // root ignores 0o000
    }
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let good = tmp.path().join("-Users-test-proj");
    fs::create_dir_all(&good).unwrap();
    for e in fs::read_dir(root().join("-Users-test-proj")).unwrap() {
        let e = e.unwrap();
        fs::copy(e.path(), good.join(e.file_name())).unwrap();
    }
    let bad = tmp.path().join("-Users-test-locked");
    fs::create_dir_all(&bad).unwrap();
    fs::set_permissions(&bad, fs::Permissions::from_mode(0o000)).unwrap();
    let d = ClaudeCode {
        root: tmp.path().to_path_buf(),
    }
    .discover();
    fs::set_permissions(&bad, fs::Permissions::from_mode(0o755)).unwrap();
    let d = d.unwrap();
    assert_eq!(d.sessions.len(), 3);
    assert_eq!(d.skipped, 2); // unsafe name + unreadable folder
}
