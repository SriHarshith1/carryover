//! Reads the real `~/.claude/projects`. Writes only to a tempdir.
//! Run by hand: `cargo test -p carryover-cli --test real_data -- --ignored`.
//! Output holds counts only, never titles, ids or paths.

use assert_cmd::Command;
use carryover_format::{SessionStatus, main_thread};
use carryover_store::Store;

#[test]
#[ignore]
fn real_claude_code_sessions_parse() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");

    let out = Command::cargo_bin("carryover")
        .unwrap()
        .env("CARRYOVER_HOME", &home)
        .env_remove("CARRYOVER_CLAUDE_ROOT")
        .args(["pull", "--all"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "pull --all failed (exit {:?})",
        out.status.code()
    );

    // The pull summary line holds counts only.
    println!("{}", String::from_utf8_lossy(&out.stdout).trim());

    let store = Store::open(&home).unwrap();
    let sessions = store.list_sessions().unwrap();
    let (mut partial, mut no_title, mut empty_main, mut no_turns) = (0u32, 0u32, 0u32, 0u32);
    for s in &sessions {
        if s.status == SessionStatus::Partial {
            partial += 1;
        }
        if s.turns == 0 {
            no_turns += 1;
            continue;
        }
        if s.title.is_none() {
            no_title += 1;
        }
        let (_, turns) = store
            .session(&s.id)
            .unwrap()
            .expect("stored session reads back");
        if main_thread(&turns, s.leaf.as_deref()).is_empty() {
            empty_main += 1;
        }
    }
    println!(
        "real data: {} sessions, {} partial, {} without turns, {} without title (with turns), {} empty main thread",
        sessions.len(),
        partial,
        no_turns,
        no_title,
        empty_main
    );
    // Stricter than the clean step: a session is Partial when over 5 % of its
    // lines fail (see carryover-clean). On the author's data none are.
    assert_eq!(partial, 0, "{partial} sessions partial");
    assert_eq!(no_title, 0, "{no_title} sessions with turns but no title");
    assert_eq!(
        empty_main, 0,
        "{empty_main} sessions with empty main thread"
    );
}
