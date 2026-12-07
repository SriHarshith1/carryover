use carryover_format::{FORMAT_VERSION, Manifest, Role, Session, SessionId, SessionStatus, Turn};
use carryover_store::{Store, StoreError, Upsert};
use jiff::Timestamp;
use rusqlite::Connection;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

fn ts(n: i64) -> Timestamp {
    Timestamp::from_second(1_700_000_000 + n).unwrap()
}

fn sess(id: &str, hash: &str, ended: i64, turns: u32) -> Session {
    Session {
        id: SessionId::new("cc", id),
        app: "claude-code".into(),
        title: Some(format!("title {id}")),
        started: ts(0),
        ended: ts(ended),
        folder: None,
        git_branch: None,
        models: vec![],
        turns,
        private: false,
        status: SessionStatus::Ok,
        source_hash: hash.into(),
        leaf: None,
    }
}

fn turn(s: &Session, id: &str, text: &str) -> Turn {
    Turn {
        session: s.id.clone(),
        id: id.into(),
        parent: None,
        role: Role::User,
        model: None,
        ts: ts(1),
        text: text.into(),
        sidechain: false,
    }
}

fn open(dir: &tempfile::TempDir) -> Store {
    Store::open(&dir.path().join("home")).unwrap()
}

#[test]
fn open_creates_layout_with_0700() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("home");
    std::fs::create_dir(&root).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
    Store::open(&root).unwrap();
    let mode = std::fs::metadata(&root).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    let m: Manifest =
        serde_json::from_slice(&std::fs::read(root.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(m.format_version, 1);
    assert!(root.join(".metadata_never_index").exists());
    assert!(root.join("sessions").is_dir());
    assert!(root.join("index.sqlite").exists());
}

#[test]
fn open_rejects_newer_format() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("home");
    std::fs::create_dir(&root).unwrap();
    let m = Manifest {
        format_version: FORMAT_VERSION + 1,
        created: ts(0),
        sources: vec![],
    };
    std::fs::write(root.join("manifest.json"), serde_json::to_vec(&m).unwrap()).unwrap();
    assert!(matches!(Store::open(&root), Err(StoreError::Format(_))));
}

#[test]
fn upsert_writes_then_is_unchanged() {
    let d = tempfile::tempdir().unwrap();
    let mut st = open(&d);
    let s = sess("a", "h1", 10, 1);
    let t = [turn(&s, "t1", "hello")];
    assert_eq!(st.upsert_session(&s, &t, 1).unwrap(), Upsert::Written);
    assert_eq!(st.upsert_session(&s, &t, 1).unwrap(), Upsert::Unchanged);
}

#[test]
fn upsert_rewrites_when_hash_changes() {
    let d = tempfile::tempdir().unwrap();
    let mut st = open(&d);
    let s = sess("a", "h1", 10, 1);
    st.upsert_session(&s, &[turn(&s, "t1", "hello")], 1)
        .unwrap();
    let s2 = sess("a", "h2", 11, 2);
    let t2 = [turn(&s2, "t1", "hello"), turn(&s2, "t2", "more")];
    assert_eq!(st.upsert_session(&s2, &t2, 1).unwrap(), Upsert::Written);
    let (got, turns) = st.session(&s2.id).unwrap().unwrap();
    assert_eq!(got, s2);
    assert_eq!(turns.len(), 2);
    assert!(st.session(&SessionId::new("cc", "zzz")).unwrap().is_none());
}

#[test]
fn session_file_uses_safe_stem() {
    let d = tempfile::tempdir().unwrap();
    let mut st = open(&d);
    let s = sess("0f1e-uuid", "h", 1, 0);
    st.upsert_session(&s, &[], 1).unwrap();
    assert!(d.path().join("home/sessions/cc_0f1e-uuid.jsonl").exists());
}

#[test]
fn sessions_index_matches_db() {
    let d = tempfile::tempdir().unwrap();
    let mut st = open(&d);
    for (i, n) in ["a", "b", "c"].iter().enumerate() {
        let s = sess(n, "h", i as i64, 0);
        st.upsert_session(&s, &[], 1).unwrap();
    }
    let text = std::fs::read_to_string(d.path().join("home/sessions.jsonl")).unwrap();
    let lines: Vec<Session> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines, st.list_sessions().unwrap());
    assert_eq!(lines[0].id, SessionId::new("cc", "c"));
}

#[test]
fn search_finds_turn_text() {
    let d = tempfile::tempdir().unwrap();
    let mut st = open(&d);
    let s = sess("a", "h", 1, 2);
    st.upsert_session(
        &s,
        &[
            turn(&s, "t1", "unrelated"),
            turn(&s, "t2", "run diskutil list now"),
        ],
        1,
    )
    .unwrap();
    let hits = st.search("diskutil", 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].session, s.id);
    assert_eq!(hits[0].turn, "t2");
    assert_eq!(hits[0].title.as_deref(), Some("title a"));
    assert!(hits[0].snippet.contains("[diskutil]"));
    assert!(st.search("   ", 10).unwrap().is_empty());
    assert!(st.search("AND OR \"", 10).unwrap().is_empty());
}

#[test]
fn unicode_round_trip() {
    let d = tempfile::tempdir().unwrap();
    let mut st = open(&d);
    let s = sess("a", "h", 1, 1);
    st.upsert_session(&s, &[turn(&s, "t1", "తెలుగు 🚀 中文")], 1)
        .unwrap();
    let (_, t) = st.session(&s.id).unwrap().unwrap();
    assert_eq!(t[0].text, "తెలుగు 🚀 中文");
}

#[test]
fn rewrite_replaces_fts_rows() {
    let d = tempfile::tempdir().unwrap();
    let mut st = open(&d);
    let s = sess("a", "h1", 1, 1);
    st.upsert_session(&s, &[turn(&s, "t1", "oldword here")], 1)
        .unwrap();
    assert_eq!(st.search("oldword", 5).unwrap().len(), 1);
    let s2 = sess("a", "h2", 2, 1);
    st.upsert_session(&s2, &[turn(&s2, "t1", "newword here")], 1)
        .unwrap();
    assert!(st.search("oldword", 5).unwrap().is_empty());
    assert_eq!(st.search("newword", 5).unwrap().len(), 1);
}

#[test]
fn marks_missing_sources() {
    let d = tempfile::tempdir().unwrap();
    let mut st = open(&d);
    let a = sess("a", "h", 1, 0);
    let b = sess("b", "h", 2, 0);
    let mut other = sess("c", "h", 3, 0);
    other.app = "other".into();
    for s in [&a, &b, &other] {
        st.upsert_session(s, &[], 1).unwrap();
    }
    assert_eq!(
        st.mark_source_missing(std::slice::from_ref(&a.id), "claude-code")
            .unwrap(),
        1
    );
    let (got, _) = st.session(&b.id).unwrap().unwrap();
    assert_eq!(got.status, SessionStatus::SourceMissing);
    let (got, _) = st.session(&other.id).unwrap().unwrap();
    assert_eq!(got.status, SessionStatus::Ok);
    let text = std::fs::read_to_string(d.path().join("home/sessions.jsonl")).unwrap();
    assert!(text.contains("source_missing"));
    assert!(d.path().join("home/sessions/cc_b.jsonl").exists());
    // second call: already marked, count stays at 0
    assert_eq!(
        st.mark_source_missing(std::slice::from_ref(&a.id), "claude-code")
            .unwrap(),
        0
    );
}

#[test]
fn parallel_upserts_do_not_corrupt() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("home");
    Store::open(&root).unwrap();
    let handles: Vec<_> = ["x", "y"]
        .into_iter()
        .map(|p| {
            let root = root.clone();
            std::thread::spawn(move || {
                let mut st = Store::open(&root).unwrap();
                for i in 0..20 {
                    let s = sess(&format!("{p}{i}"), "h", i, 1);
                    st.upsert_session(&s, &[turn(&s, "t", "word")], 1).unwrap();
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    let st = Store::open(&root).unwrap();
    assert_eq!(st.list_sessions().unwrap().len(), 40);
    let text = std::fs::read_to_string(root.join("sessions.jsonl")).unwrap();
    assert_eq!(text.lines().count(), 40);
}

#[test]
fn crash_during_write_keeps_old_file() {
    let d = tempfile::tempdir().unwrap();
    let mut st = open(&d);
    let s = sess("a", "h1", 1, 1);
    let t1 = [turn(&s, "t1", "v1")];
    st.upsert_session(&s, &t1, 1).unwrap();
    let dir = d.path().join("home/sessions");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    let s2 = sess("a", "h2", 2, 1);
    let r = st.upsert_session(&s2, &[turn(&s2, "t1", "v2")], 1);
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(r.is_err());
    let (got, turns) = st.session(&s.id).unwrap().unwrap();
    assert_eq!(got, s);
    assert_eq!(turns, t1.to_vec());
}

#[test]
fn new_session_is_facts_pending() {
    let d = tempfile::tempdir().unwrap();
    let mut st = open(&d);
    let s = sess("a", "h1", 1, 0);
    st.upsert_session(&s, &[], 1).unwrap();
    assert_eq!(st.facts_pending().unwrap(), vec![s.id.clone()]);
    // clear the flag directly, then check Unchanged leaves it and a rewrite sets it
    let db = rusqlite::Connection::open(d.path().join("home/index.sqlite")).unwrap();
    db.execute("UPDATE sessions SET facts_pending = 0", [])
        .unwrap();
    assert_eq!(st.upsert_session(&s, &[], 1).unwrap(), Upsert::Unchanged);
    assert!(st.facts_pending().unwrap().is_empty());
    let s2 = sess("a", "h2", 2, 0);
    st.upsert_session(&s2, &[], 1).unwrap();
    assert_eq!(st.facts_pending().unwrap(), vec![s.id.clone()]);
}

#[test]
fn last_pull_updates_manifest() {
    let d = tempfile::tempdir().unwrap();
    let mut st = open(&d);
    st.set_last_pull("claude-code", "/p", ts(5)).unwrap();
    st.set_last_pull("claude-code", "/p", ts(9)).unwrap();
    let m: Manifest =
        serde_json::from_slice(&std::fs::read(d.path().join("home/manifest.json")).unwrap())
            .unwrap();
    assert_eq!(m.sources.len(), 1);
    assert_eq!(m.sources[0].last_pull, Some(ts(9)));
}

#[test]
fn lock_timeout_returns_error() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("home");
    let _first = Store::open(&root).unwrap();
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(Path::new(&root).join(".lock"))
        .unwrap();
    let mut lock = fd_lock::RwLock::new(f);
    let _guard = lock.write().unwrap();
    let mut st = Store::open(&root)
        .unwrap()
        .with_lock_timeout(Duration::from_millis(200));
    let s = sess("a", "h", 1, 0);
    let start = Instant::now();
    let r = st.upsert_session(&s, &[], 1);
    assert!(matches!(r, Err(StoreError::LockTimeout)));
    assert!(start.elapsed() < Duration::from_secs(1));
}

#[test]
fn lock_timeout_waits_for_release() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("home");
    let _first = Store::open(&root).unwrap();
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join(".lock"))
        .unwrap();
    let holder = std::thread::spawn(move || {
        let mut lock = fd_lock::RwLock::new(f);
        let guard = lock.write().unwrap();
        std::thread::sleep(Duration::from_millis(100));
        drop(guard);
    });
    std::thread::sleep(Duration::from_millis(20));
    let mut st = Store::open(&root)
        .unwrap()
        .with_lock_timeout(Duration::from_millis(1000));
    let s = sess("a", "h", 1, 0);
    assert_eq!(st.upsert_session(&s, &[], 1).unwrap(), Upsert::Written);
    holder.join().unwrap();
}

#[test]
fn equal_hash_with_new_status_updates_row_and_index() {
    let d = tempfile::tempdir().unwrap();
    let mut st = open(&d);
    let a = sess("a", "h", 1, 0);
    st.upsert_session(&a, &[], 1).unwrap();
    st.mark_source_missing(&[], "claude-code").unwrap();
    let (got, _) = st.session(&a.id).unwrap().unwrap();
    assert_eq!(got.status, SessionStatus::SourceMissing);
    assert_eq!(st.upsert_session(&a, &[], 1).unwrap(), Upsert::Unchanged);
    let (got, _) = st.session(&a.id).unwrap().unwrap();
    assert_eq!(got.status, SessionStatus::Ok);
    let text = std::fs::read_to_string(d.path().join("home/sessions.jsonl")).unwrap();
    assert!(!text.contains("source_missing"), "{text}");
}

#[test]
fn deadline_bounds_the_lock_wait() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("home");
    let _first = Store::open(&root).unwrap();
    let held = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join(".lock"))
        .unwrap();
    held.lock().unwrap();
    let start = Instant::now();
    let mut st = Store::open_with_busy(&root, Duration::from_millis(100))
        .unwrap()
        .with_deadline(start + Duration::from_millis(300));
    let r = st.upsert_session(&sess("a", "h", 1, 0), &[], 1);
    assert!(matches!(r, Err(StoreError::LockTimeout)));
    assert!(
        start.elapsed() < Duration::from_millis(900),
        "{:?}",
        start.elapsed()
    );
}

/// The Plan 1 schema, copied before Plan 2 changed `schema.sql`.
const PLAN1_DDL: &str = r#"CREATE TABLE IF NOT EXISTS sessions (
    id TEXT PRIMARY KEY,
    json TEXT NOT NULL,
    source_hash TEXT NOT NULL,
    ended TEXT NOT NULL,
    facts_pending INTEGER NOT NULL DEFAULT 1
);
CREATE INDEX IF NOT EXISTS sessions_ended ON sessions(ended DESC);
CREATE VIRTUAL TABLE IF NOT EXISTS turns_fts USING fts5(session UNINDEXED, turn UNINDEXED, text);
"#;

#[test]
fn private_survives_upsert() {
    let d = tempfile::tempdir().unwrap();
    let mut st = open(&d);
    let s = sess("p", "h1", 10, 1);
    st.upsert_session(&s, &[turn(&s, "t1", "a")], 1).unwrap();
    assert!(st.set_private(&s.id, true).unwrap());
    let s2 = sess("p", "h2", 20, 2);
    assert_eq!(
        st.upsert_session(&s2, &[turn(&s2, "t1", "a"), turn(&s2, "t2", "b")], 1)
            .unwrap(),
        Upsert::Written
    );
    assert!(st.session(&s.id).unwrap().unwrap().0.private);
    assert!(st.list_sessions().unwrap()[0].private);
    let idx = std::fs::read_to_string(st.root().join("sessions.jsonl")).unwrap();
    assert!(idx.contains("\"private\":true"), "{idx}");
}

#[test]
fn new_clean_version_rewrites() {
    let d = tempfile::tempdir().unwrap();
    let mut st = open(&d);
    let s = sess("v", "h1", 10, 0);
    assert_eq!(st.upsert_session(&s, &[], 1).unwrap(), Upsert::Written);
    assert_eq!(st.upsert_session(&s, &[], 1).unwrap(), Upsert::Unchanged);
    assert_eq!(st.upsert_session(&s, &[], 2).unwrap(), Upsert::Written);
    assert_eq!(st.upsert_session(&s, &[], 2).unwrap(), Upsert::Unchanged);
}

#[test]
fn opens_plan1_store_and_migrates() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("home");
    std::fs::create_dir(&root).unwrap();
    let s = sess("old", "h1", 10, 0);
    {
        let db = Connection::open(root.join("index.sqlite")).unwrap();
        db.execute_batch(PLAN1_DDL).unwrap();
        db.execute(
            "INSERT INTO sessions(id, json, source_hash, ended, facts_pending) VALUES (?1, ?2, ?3, ?4, 1)",
            rusqlite::params![s.id.as_str(), serde_json::to_string(&s).unwrap(), "h1", "x"],
        )
        .unwrap();
    }
    let st = Store::open(&root).unwrap();
    let list = st.list_sessions().unwrap();
    assert_eq!(list.len(), 1);
    assert!(!list[0].private);
    assert!(st.set_private(&s.id, true).unwrap());
    drop(st);
    let st = Store::open(&root).unwrap();
    assert!(st.list_sessions().unwrap()[0].private);
}

#[test]
fn set_private_unknown_is_false() {
    let d = tempfile::tempdir().unwrap();
    let st = open(&d);
    assert!(!st.set_private(&SessionId::new("cc", "nope"), true).unwrap());
}

#[test]
fn parallel_first_open_both_succeed() {
    for _ in 0..5 {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("home");
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let r = root.clone();
                std::thread::spawn(move || Store::open(&r).map(|_| ()).map_err(|e| e.to_string()))
            })
            .collect();
        for h in handles {
            h.join().unwrap().unwrap();
        }
    }
}

#[test]
fn refuses_non_empty_dir_without_manifest() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("mine");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("notes.txt"), "x").unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(Store::open(&root).is_err());
    let mode = std::fs::metadata(&root).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o755);
    assert!(!root.join("manifest.json").exists());
}

#[test]
fn pull_rewrites_index_once() {
    let dir = tempfile::tempdir().unwrap();
    let mut st = open(&dir);
    st.defer_index(true).unwrap();
    for i in 0..20 {
        let s = sess(&format!("s{i}"), "h", i, 1);
        let t = vec![turn(&s, "t1", "hi")];
        st.upsert_session(&s, &t, 2).unwrap();
    }
    assert_eq!(st.index_writes(), 0);
    st.defer_index(false).unwrap();
    assert_eq!(st.index_writes(), 1);
    let idx = std::fs::read_to_string(dir.path().join("home/sessions.jsonl")).unwrap();
    assert_eq!(idx.lines().count(), 20);
}

#[test]
fn migrate_adds_facts_last_turn() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("home");
    std::fs::create_dir(&root).unwrap();
    let s = sess("old", "h1", 10, 0);
    {
        let db = Connection::open(root.join("index.sqlite")).unwrap();
        db.execute_batch(PLAN1_DDL).unwrap();
        db.execute(
            "INSERT INTO sessions(id, json, source_hash, ended, facts_pending) VALUES (?1, ?2, ?3, ?4, 1)",
            rusqlite::params![s.id.as_str(), serde_json::to_string(&s).unwrap(), "h1", "x"],
        )
        .unwrap();
    }
    let st = Store::open(&root).unwrap();
    assert_eq!(st.facts_last_turn(&s.id).unwrap(), None);
}

#[test]
fn log_does_not_claim_a_foreign_dir() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("mine");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("notes.txt"), "x").unwrap();
    carryover_store::log_event(&root, "hook_error", &[]);
    assert!(!root.join("logs").exists());
    assert!(Store::open(&root).is_err());
}
