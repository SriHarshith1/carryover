use carryover_facts::run::{RunError, run_pending};
use carryover_facts::testing::ScriptedLlm;
use carryover_facts::{FactsConfig, LlmError};
use carryover_format::{Role, Session, SessionId, SessionStatus, Turn};
use carryover_store::Store;
use jiff::Timestamp;
use std::path::{Path, PathBuf};

fn put(root: &Path, id: &str, ended: i64) -> SessionId {
    let mut st = Store::open(root).unwrap();
    let s = Session {
        id: SessionId::new("cc", id),
        app: "claude-code".into(),
        title: None,
        started: Timestamp::from_second(1_700_000_000).unwrap(),
        ended: Timestamp::from_second(1_700_000_000 + ended).unwrap(),
        folder: None,
        git_branch: None,
        models: vec![],
        turns: 1,
        private: false,
        status: SessionStatus::Ok,
        source_hash: format!("sha256:{id}"),
        leaf: Some("u1".into()),
    };
    let t = Turn {
        session: s.id.clone(),
        id: "u1".into(),
        parent: None,
        role: Role::User,
        model: None,
        ts: s.started,
        text: format!("synthetic chat {id}"),
        sidechain: false,
    };
    st.upsert_session(&s, &[t], 2).unwrap();
    s.id
}

fn setup() -> (tempfile::TempDir, PathBuf, SessionId, SessionId) {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("home");
    let a = put(&root, "a", 10);
    let b = put(&root, "b", 20);
    (d, root, a, b)
}

fn one(text: &str) -> String {
    serde_json::json!({"facts": [{"text": text, "kind": "project", "turn": "t1", "supersedes": null}]})
        .to_string()
}

fn pending(root: &Path) -> Vec<SessionId> {
    Store::open(root).unwrap().facts_pending().unwrap()
}

#[test]
fn runs_all_pending_and_clears_them() {
    let (_d, root, _, _) = setup();
    let llm = ScriptedLlm::ok(&[&one("Works on project B"), &one("Works on project A")]);
    let r = run_pending(&root, &llm, &FactsConfig::default(), None).unwrap();
    assert_eq!((r.done, r.facts_added, r.kept_pending), (2, 2, 0));
    assert_eq!(r.ollama, None);
    assert!(pending(&root).is_empty());
    let lines = std::fs::read_to_string(root.join("facts.jsonl")).unwrap();
    assert_eq!(lines.lines().count(), 2);
}

#[test]
fn ollama_down_keeps_everything_pending() {
    let (_d, root, _, _) = setup();
    let llm = ScriptedLlm::down(LlmError::Unreachable);
    let r = run_pending(&root, &llm, &FactsConfig::default(), None).unwrap();
    assert_eq!(r.ollama, Some("unreachable"));
    assert_eq!(r.kept_pending, 2);
    assert_eq!(llm.calls(), 0);
    assert_eq!(pending(&root).len(), 2);
}

#[test]
fn stops_on_mid_run_llm_error() {
    let (_d, root, _, _) = setup();
    let llm = ScriptedLlm::new(vec![Ok(one("Works on project B")), Err(LlmError::Timeout)]);
    let r = run_pending(&root, &llm, &FactsConfig::default(), None).unwrap();
    assert_eq!((r.done, r.kept_pending), (1, 1));
    assert_eq!(r.ollama, Some("timeout"));
    assert_eq!(pending(&root).len(), 1);
}

#[test]
fn private_session_is_skipped() {
    let (_d, root, a, _) = setup();
    Store::open(&root).unwrap().set_private(&a, true).unwrap();
    let llm = ScriptedLlm::ok(&[&one("Works on project B")]);
    let r = run_pending(&root, &llm, &FactsConfig::default(), None).unwrap();
    assert_eq!((r.done, r.skipped_private), (1, 0));
    assert_eq!(llm.calls(), 1);
    // Not listed while private; listed again once it is not private.
    assert!(pending(&root).is_empty());
    Store::open(&root).unwrap().set_private(&a, false).unwrap();
    assert_eq!(pending(&root), vec![a]);
}

#[test]
fn second_run_is_busy() {
    let (_d, root, _, _) = setup();
    let f = std::fs::File::create(root.join("facts.lock")).unwrap();
    f.lock().unwrap();
    let llm = ScriptedLlm::ok(&[]);
    assert!(matches!(
        run_pending(&root, &llm, &FactsConfig::default(), None),
        Err(RunError::Busy)
    ));
    assert_eq!(pending(&root).len(), 2);
}

#[test]
fn only_runs_one_session() {
    let (_d, root, a, b) = setup();
    let llm = ScriptedLlm::ok(&[&one("Works on project B")]);
    let r = run_pending(&root, &llm, &FactsConfig::default(), Some(&b)).unwrap();
    assert_eq!(r.done, 1);
    assert_eq!(pending(&root), vec![a]);
}

#[test]
fn nothing_pending_does_not_call_ollama() {
    let (_d, root, a, b) = setup();
    let st = Store::open(&root).unwrap();
    st.apply_facts(&a, "sha256:a", &[], None).unwrap();
    st.apply_facts(&b, "sha256:b", &[], None).unwrap();
    let llm = ScriptedLlm::down(LlmError::Unreachable);
    let r = run_pending(&root, &llm, &FactsConfig::default(), None).unwrap();
    assert_eq!((r.done, r.kept_pending, r.ollama), (0, 0, None));
}

#[test]
fn private_session_facts_are_not_shown_to_the_model() {
    let (_d, root, a, b) = setup();
    let llm = ScriptedLlm::ok(&[&one("Works at Acme on X")]);
    let r = run_pending(&root, &llm, &FactsConfig::default(), Some(&a)).unwrap();
    assert_eq!(r.facts_added, 1);
    Store::open(&root).unwrap().set_private(&a, true).unwrap();
    let llm = ScriptedLlm::ok(&[&one("Works on project B")]);
    run_pending(&root, &llm, &FactsConfig::default(), Some(&b)).unwrap();
    assert_eq!(llm.calls(), 1);
    assert!(!llm.prompts()[0].contains("Acme"), "{:?}", llm.prompts());
}

#[test]
fn run_marks_last_start() {
    let (_d, root, _, _) = setup();
    let llm = ScriptedLlm::ok(&[&one("A"), &one("B")]);
    run_pending(&root, &llm, &FactsConfig::default(), None).unwrap();
    assert!(carryover_facts::run::ran_within(
        &root,
        std::time::Duration::from_secs(60)
    ));
    let d2 = tempfile::tempdir().unwrap();
    assert!(!carryover_facts::run::ran_within(
        d2.path(),
        std::time::Duration::from_secs(60)
    ));
}

#[test]
fn second_run_sends_only_new_turns() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("home");
    let mk = |n: usize, hash: &str| {
        let mut st = Store::open(&root).unwrap();
        let turns: Vec<Turn> = (0..n)
            .map(|i| Turn {
                session: SessionId::new("cc", "inc"),
                id: format!("u{}", i + 1),
                parent: (i > 0).then(|| format!("u{i}")),
                role: if i % 2 == 0 {
                    Role::User
                } else {
                    Role::Assistant
                },
                model: None,
                ts: Timestamp::from_second(1_700_000_000 + i as i64).unwrap(),
                text: format!("line {i}"),
                sidechain: false,
            })
            .collect();
        let s = Session {
            id: SessionId::new("cc", "inc"),
            app: "claude-code".into(),
            title: None,
            started: Timestamp::from_second(1_700_000_000).unwrap(),
            ended: Timestamp::from_second(1_700_000_100).unwrap(),
            folder: None,
            git_branch: None,
            models: vec![],
            turns: n as u32,
            private: false,
            status: SessionStatus::Ok,
            source_hash: hash.into(),
            leaf: Some(format!("u{n}")),
        };
        st.upsert_session(&s, &turns, 2).unwrap();
    };
    mk(10, "sha256:v1");
    let llm = ScriptedLlm::ok(&[r#"{"facts": []}"#]);
    run_pending(&root, &llm, &FactsConfig::default(), None).unwrap();
    mk(12, "sha256:v2");
    let llm2 = ScriptedLlm::ok(&[r#"{"facts": []}"#]);
    run_pending(&root, &llm2, &FactsConfig::default(), None).unwrap();
    let p = llm2.prompts().join("\n");
    assert!(p.contains("[t11]"), "{p}");
    assert!(!p.contains("[t1] "), "{p}");
}

#[test]
fn missing_session_file_does_not_stop_run() {
    let (_d, root, _a, b) = setup();
    // b is newest, so it runs first; its file is gone.
    std::fs::remove_file(
        root.join("sessions")
            .join(format!("{}.jsonl", b.file_stem())),
    )
    .unwrap();
    let llm = ScriptedLlm::ok(&[&one("Works on project A")]);
    let r = run_pending(&root, &llm, &FactsConfig::default(), None).unwrap();
    assert_eq!(r.done, 1, "{r:?}");
    assert_eq!(r.missing, 1, "{r:?}");
}

#[test]
fn private_not_listed_pending() {
    let (_d, root, a, _b) = setup();
    Store::open(&root).unwrap().set_private(&a, true).unwrap();
    assert!(!pending(&root).contains(&a));
}

#[test]
fn stale_facts_file_rewritten_on_run() {
    let (_d, root, _a, _b) = setup();
    let llm = ScriptedLlm::ok(&[&one("Works on project B"), &one("Works on project A")]);
    run_pending(&root, &llm, &FactsConfig::default(), None).unwrap();
    std::fs::write(root.join("facts.jsonl"), "").unwrap();
    // A new pending session makes the next run start; Ollama is down, so
    // no apply_facts runs: only the start-of-run sync can fix the file.
    put(&root, "c", 30);
    let llm = ScriptedLlm::down(LlmError::Unreachable);
    run_pending(&root, &llm, &FactsConfig::default(), None).unwrap();
    let body = std::fs::read_to_string(root.join("facts.jsonl")).unwrap();
    assert_eq!(body.lines().count(), 2, "{body}");
}
