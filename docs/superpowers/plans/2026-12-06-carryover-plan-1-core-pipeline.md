# Carryover Plan 1: Core Pipeline Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Copy every Claude Code session into a local, clean, searchable store, through a CLI and a Stop hook.

**Architecture:** A Cargo workspace with one crate per job (`format`, `adapters`, `clean`, `store`) and one binary (`carryover`). The Claude Code adapter reads JSONL line by line, the cleaner turns raw records into turns, and the store writes JSONL files plus a SQLite FTS5 index under `~/.carryover`. A Stop hook runs `pull` for one session.

**Tech Stack:** Rust (stable, edition 2024), serde/serde_json, chrono, thiserror, sha2, regex, rusqlite (`bundled`, FTS5), tempfile, fd-lock, clap (derive), schemars, anyhow (binary only). Dev: assert_cmd, predicates, insta.

**Spec:** `docs/superpowers/specs/2026-12-06-carryover-design.md`

**Sub-plans of the spec (each one ships working software):**
1. **This plan:** format, Claude Code adapter, cleaner, store, CLI `pull` / `search` / `show`, Stop hook.
2. Gate + local UI + MCP server (`request_context`, `get_approved`) + paste pack + audit log + threat model.
3. Facts through local Ollama (localhost-only client).
4. Hardening + evals: no-network CI job, fuzz tests, payload leak tests, Python eval suite, FileVault warning.

## Global Constraints

- Every crate root has `#![forbid(unsafe_code)]`.
- No network code in this plan. No crate in this plan depends on an HTTP client.
- Store root: `~/.carryover/`, override with env `CARRYOVER_HOME`. Permissions `0700`. Contains an empty `.metadata_never_index` file.
- Claude Code source root: `~/.claude/projects`, override with env `CARRYOVER_CLAUDE_ROOT`.
- `FORMAT_VERSION = 1`.
- Session ID = app prefix + `:` + source ID. Claude Code prefix: `cc`. Example: `cc:c9c635f8-da12-4ed7-bd23-d5e628678188`.
- Session status `partial` when more than 5% of lines fail: `bad_lines * 100 > total_lines * 5`.
- Hook always exits 0 and finishes within 2 seconds.
- Logs hold IDs, counts and error kinds only, never session text.
- No real session content in the repo. All fixtures are synthetic.
- Commits: no Co-Authored-By trailer. Author is already set in the repo config.

## Review Focus

1. **A session that Claude Code is still writing:** the Stop hook can fire while the last line is half written. Expected: that line counts as one bad line, the session stays `ok` if under 5%, and the next pull picks it up. Test in Task 3 (`truncated_last_line_is_one_bad_line`).
2. **Very large sessions (tens of MB):** expected: the adapter streams lines and never loads the whole file into one `String`. Test in Task 3 (`reads_20k_lines`).
3. **Unicode in content (emoji, Telugu, CJK):** expected: text survives clean, store and show unchanged. Test in Task 5 (`unicode_round_trip`).
4. **Odd source file names:** a file name that is not a UUID-like ID could become a path in the store. Expected: only names matching `^[A-Za-z0-9-]{1,64}$` are read, others are skipped. Test in Task 3 (`skips_unsafe_file_names`).
5. **An existing `~/.claude/settings.json`** with other hooks (the user already has a Stop hook) or with invalid JSON. Expected: install keeps all other hooks, runs twice without a duplicate, and refuses to write invalid JSON. Tests in Task 7.

---

### Task 0: Toolchain and workspace

**Files:**
- Create: `Cargo.toml` (workspace), `rust-toolchain.toml`, `.gitignore`, `clippy.toml`
- Create: `crates/format/`, `crates/adapters/`, `crates/clean/`, `crates/store/`, `crates/cli/` (each with `Cargo.toml` and `src/lib.rs` or `src/main.rs`)
- Create: `.github/workflows/ci.yml`

**Interfaces:**
- Produces: crate names `carryover-format`, `carryover-adapters`, `carryover-clean`, `carryover-store`, and binary `carryover` (crate `carryover-cli`, `[[bin]] name = "carryover"`).

- [ ] **Step 1: Install Rust** (the Mac has no Rust yet). The user runs `brew install rustup && rustup-init -y` or the installer from rustup.rs. Check: `cargo --version` prints 1.85 or later.
- [ ] **Step 2: Create the workspace.** `resolver = "3"`, `edition = "2024"` in `[workspace.package]`, shared `[workspace.dependencies]` for the stack above. `rust-toolchain.toml`: `channel = "stable"`, components `rustfmt`, `clippy`. `.gitignore`: `target/`.
- [ ] **Step 3: Add `#![forbid(unsafe_code)]`** to each crate root and one smoke test in `crates/format/src/lib.rs`: `#[test] fn smoke() { assert_eq!(2 + 2, 4); }`.
- [ ] **Step 4: Verify.** Run: `cargo test --workspace && cargo clippy --workspace -- -D warnings && cargo fmt --check`. Expected: all pass.
- [ ] **Step 5: CI.** `ci.yml` on push and pull request: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo deny check` (with a `deny.toml` that allows MIT, Apache-2.0, BSD-2/3, ISC, Unicode-3.0, Zlib), `cargo audit`.
- [ ] **Step 6: Commit.** `git commit -m "chore: cargo workspace, toolchain and CI"`

---

### Task 1: `format` crate (types, version check, JSON Schema)

**Files:**
- Create: `crates/format/src/lib.rs`, `crates/format/src/ids.rs`, `crates/format/src/thread.rs`
- Test: `crates/format/tests/format.rs`

**Interfaces:**
- Produces (all `Serialize`, `Deserialize`, `JsonSchema`, `Debug`, `Clone`, `PartialEq`; enums `#[serde(rename_all = "snake_case")]`):
  - `pub const FORMAT_VERSION: u32 = 1;`
  - `pub struct SessionId(String)` (serde transparent). `SessionId::new(prefix: &str, source_id: &str) -> SessionId`, `as_str(&self) -> &str`, `file_stem(&self) -> String` (replaces `:` with `_`).
  - `pub struct Manifest { format_version: u32, created: DateTime<Utc>, sources: Vec<SourceInfo> }`
  - `pub struct SourceInfo { app: String, path: String, last_pull: Option<DateTime<Utc>> }`
  - `pub enum SessionStatus { Ok, Partial, SourceMissing }`
  - `pub struct Session { id: SessionId, app: String, title: Option<String>, started: DateTime<Utc>, ended: DateTime<Utc>, folder: Option<String>, git_branch: Option<String>, models: Vec<String>, turns: u32, private: bool, status: SessionStatus, source_hash: String, leaf: Option<String> }` (`leaf` is an addition to the spec's record: the kept turn ID that ends the main thread)
  - `pub enum Role { User, Assistant, ToolSummary }`
  - `pub struct Turn { session: SessionId, id: String, parent: Option<String>, role: Role, model: Option<String>, ts: DateTime<Utc>, text: String, sidechain: bool }`
  - `pub struct SourceRef { session: SessionId, turn: String }`
  - `pub enum FactStatus { Active, Superseded }`
  - `pub struct Fact { id: String, text: String, kind: String, status: FactStatus, supersedes: Option<String>, source: SourceRef, created: DateTime<Utc> }`
  - `pub fn check_version(m: &Manifest) -> Result<(), FormatError>`; `FormatError::UnsupportedVersion { found: u32, supported: u32 }`
  - `pub fn json_schema() -> serde_json::Value` (one object with a definition for each type above)
  - `pub fn main_thread<'a>(turns: &'a [Turn], leaf: Option<&str>) -> Vec<&'a Turn>` in `thread.rs`

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn session_id_has_prefix_and_safe_file_stem() {
    let id = SessionId::new("cc", "abc-123");
    assert_eq!(id.as_str(), "cc:abc-123");
    assert_eq!(id.file_stem(), "cc_abc-123");
}
#[test] fn turn_round_trips_as_json() { /* build a Turn with role ToolSummary; to_string then from_str; assert_eq */ }
#[test] fn role_serializes_snake_case() { assert_eq!(serde_json::to_string(&Role::ToolSummary).unwrap(), "\"tool_summary\""); }
#[test] fn rejects_unknown_format_version() {
    // Manifest with format_version 2
    assert_eq!(check_version(&m), Err(FormatError::UnsupportedVersion { found: 2, supported: 1 }));
}
#[test] fn schema_names_every_type() {
    let s = json_schema().to_string();
    for name in ["Manifest", "Session", "Turn", "Fact", "SourceRef"] { assert!(s.contains(name)); }
}
#[test] fn main_thread_follows_parents_from_leaf() {
    // turns: a (root) -> b -> c, and a -> x (other branch). leaf = Some("c")
    assert_eq!(ids(main_thread(&turns, Some("c"))), ["a", "b", "c"]);
}
#[test] fn main_thread_without_leaf_uses_latest_non_sidechain_turn() {
    // same tree, x has the latest ts but sidechain = true, c is the latest non-sidechain
    assert_eq!(ids(main_thread(&turns, None)), ["a", "b", "c"]);
}
```

- [ ] **Step 2: Run** `cargo test -p carryover-format`. Expected: FAIL (types not defined).
- [ ] **Step 3: Implement** the types and functions above. `main_thread`: index turns by `id`, start at the leaf (or the non-sidechain turn with the latest `ts`), walk `parent` to the root, reverse. A leaf ID not in `turns` falls back to the no-leaf rule.
- [ ] **Step 4: Run** `cargo test -p carryover-format`. Expected: PASS.
- [ ] **Step 5: Commit.** `git commit -m "feat(format): open format types, version check, schema, main thread"`

---

### Task 2: Synthetic Claude Code fixtures

**Files:**
- Create: `crates/adapters/tests/fixtures/claude_code/<folder>/` with:
  - `11111111-1111-1111-1111-111111111111.jsonl` (basic)
  - `22222222-2222-2222-2222-222222222222.jsonl` (branch + sidechain + titles)
  - `33333333-3333-3333-3333-333333333333.jsonl` (broken lines + unknown types + truncated last line)
  - `not a uuid.jsonl` (unsafe name, valid content)
- Create: `crates/adapters/tests/fixtures/README.md` (one line: synthetic, shapes copied from Claude Code, no real content)

**Interfaces:**
- Produces: the fixture files that Tasks 3 to 5 read. Record shapes, from the real files:
  - `user`: `{type, uuid, parentUuid, sessionId, timestamp, cwd, gitBranch, isSidechain, message: {role: "user", content: <string | [parts]>}}`
  - `assistant`: same top fields plus `message: {id, model, role: "assistant", content: [one part]}`. One record per content part, so one API message spans several records with the same `message.id`.
  - Parts: `{type: "text", text}`, `{type: "thinking", thinking, signature}`, `{type: "tool_use", name, input}`, `{type: "tool_result", tool_use_id, content, is_error}` (inside a `user` record).
  - Noise records that also carry `uuid`/`parentUuid`: `attachment`, `system`. Noise records without `uuid`: `file-history-snapshot`, `cost-state`, `mode`, `permission-mode`.
  - Title records: `{type: "ai-title", aiTitle}`, `{type: "custom-title", customTitle}`. Leaf: `{type: "last-prompt", leafUuid}`.

- [ ] **Step 1: Write the basic fixture:** user text → assistant thinking → assistant text (same `message.id`) → assistant tool_use `Bash` with `input.command = "diskutil info /"` → user tool_result → `attachment` record (with `uuid`, parent = tool_result) → assistant text whose `parentUuid` is the attachment → `ai-title "Disk check"` → `last-prompt` pointing at the last assistant record. Include one emoji and one Telugu word in a text part. Include a fake key `sk-test0000000000000000000000` in one user message.
- [ ] **Step 2: Write the branch fixture:** a root user message with two child branches; one branch marked `isSidechain: true`; both `ai-title` and a later `custom-title "My title"`; `last-prompt` on the non-sidechain branch.
- [ ] **Step 3: Write the broken fixture:** 40 valid lines, 1 line of invalid JSON in the middle, 1 record with `type: "future-thing"`, and a last line cut in half (no closing brace, no newline).
- [ ] **Step 4: Commit.** `git commit -m "test: synthetic Claude Code fixtures"`

---

### Task 3: `adapters` crate (trait + Claude Code adapter)

**Files:**
- Create: `crates/adapters/src/lib.rs`, `crates/adapters/src/claude_code.rs`
- Test: `crates/adapters/tests/claude_code.rs`

**Interfaces:**
- Consumes: fixtures from Task 2.
- Produces:
  - `pub struct SourceSession { pub source_id: String, pub path: PathBuf, pub hash: String }` (`hash` = `"sha256:" + hex`)
  - `pub enum RawPart { Text(String), Thinking, ToolUse { name: String, input: serde_json::Value }, ToolResult { is_error: bool, text: String } }`
  - `pub enum RawKind { User, Assistant }`
  - `pub struct RawRecord { pub uuid: String, pub parent: Option<String>, pub ts: DateTime<Utc>, pub kind: RawKind, pub message_id: Option<String>, pub model: Option<String>, pub cwd: Option<String>, pub git_branch: Option<String>, pub sidechain: bool, pub parts: Vec<RawPart> }`
  - `pub struct RawSession { pub source_id: String, pub records: Vec<RawRecord>, pub parents: HashMap<String, Option<String>>, pub title: Option<String>, pub leaf: Option<String>, pub total_lines: u32, pub bad_lines: u32, pub unknown_types: u32 }` (`parents` holds the parent link of **every** record with a `uuid`, noise records included)
  - `pub struct Discovery { pub sessions: Vec<SourceSession>, pub skipped: u32 }` (`skipped` = `.jsonl` files with an unsafe name)
  - `pub trait SourceAdapter { fn app(&self) -> &'static str; fn prefix(&self) -> &'static str; fn discover(&self) -> Result<Discovery, AdapterError>; fn read(&self, s: &SourceSession) -> Result<RawSession, AdapterError>; }`
  - `pub struct ClaudeCode { pub root: PathBuf }` with `ClaudeCode::from_env() -> ClaudeCode` (reads `CARRYOVER_CLAUDE_ROOT`, default `$HOME/.claude/projects`). `app() = "claude-code"`, `prefix() = "cc"`.
  - `pub fn source_session(path: &Path) -> Result<Option<SourceSession>, AdapterError>` (`None` for an unsafe name; used by the hook)

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn discovers_safe_jsonl_files_only() { /* discover() on fixtures root: 3 sessions, source_ids are the 3 UUIDs */ }
#[test] fn skips_unsafe_file_names() { /* "not a uuid" is not among the discovered source_ids; discovery.skipped == 1 */ }
#[test] fn hash_changes_when_file_changes() { /* copy fixture to tempdir, discover, append a line, discover: hash differs */ }
#[test] fn reads_parts_and_drops_noise() {
    // basic: records contain only User/Assistant kinds; first assistant record has RawPart::Thinking;
    // a RawPart::ToolUse { name: "Bash", .. } exists; parents contains the attachment's uuid
}
#[test] fn custom_title_wins_over_ai_title() { /* branch fixture: title == Some("My title") */ }
#[test] fn reads_leaf_from_last_prompt() { /* branch fixture: leaf == Some(<uuid from fixture>) */ }
#[test] fn counts_bad_lines_and_unknown_types() {
    // broken fixture: total_lines == 43, bad_lines == 2 (invalid JSON + truncated last line), unknown_types == 1
}
#[test] fn truncated_last_line_is_one_bad_line() { /* covered by the counts above; also: records.len() matches the valid user/assistant lines */ }
#[test] fn reads_20k_lines() { /* write 20_000 generated user/assistant lines to a tempfile; read() returns 20_000 records */ }
#[test] fn user_content_as_plain_string_becomes_one_text_part() {}
```

- [ ] **Step 2: Run** `cargo test -p carryover-adapters`. Expected: FAIL.
- [ ] **Step 3: Implement.** `discover`: read `root/*/` one level deep, keep `*.jsonl` whose stem matches `^[A-Za-z0-9-]{1,64}$`. Hash with a streaming `Sha256` over a `BufReader`. `read`: `BufReader::lines()`, parse each line as `serde_json::Value`; a parse failure increments `bad_lines`; a known noise type is skipped silently; an unknown type increments `unknown_types`; record every `uuid` → `parentUuid` in `parents`; for `custom-title` keep the last value, and use it over the last `ai-title`.
- [ ] **Step 4: Run** `cargo test -p carryover-adapters`. Expected: PASS.
- [ ] **Step 5: Commit.** `git commit -m "feat(adapters): source adapter trait and Claude Code adapter"`

---

### Task 4: `clean` crate (turns, tool summaries, secret redaction)

**Files:**
- Create: `crates/clean/src/lib.rs`, `crates/clean/src/redact.rs`, `crates/clean/src/summary.rs`
- Test: `crates/clean/tests/clean.rs`, `crates/clean/tests/redact.rs`, snapshots in `crates/clean/tests/snapshots/`

**Interfaces:**
- Consumes: `RawSession`, `RawRecord`, `RawPart` (Task 3); `Turn`, `Role`, `Session`, `SessionId`, `SessionStatus` (Task 1).
- Produces:
  - `pub enum RedactKind { ApiKey, GithubToken, AwsKey, Jwt, PrivateKey, Email, Phone }`
  - `pub struct Hit { pub kind: RedactKind, pub start: usize, pub end: usize }`
  - `pub struct Redactor` with `Redactor::builtin() -> Redactor`, `with_rule(self, name: &str, pattern: &str) -> Result<Redactor, regex::Error>`, `redact(&self, text: &str, kinds: KindSet) -> (String, Vec<Hit>)`
  - `pub enum KindSet { Secrets, All }` (`Secrets` = ApiKey, GithubToken, AwsKey, Jwt, PrivateKey and user rules; `All` adds Email, Phone)
  - `pub fn clean(raw: &RawSession, prefix: &str, source_hash: &str, redactor: &Redactor) -> (Session, Vec<Turn>)`
- **Decision:** the cleaner redacts `KindSet::Secrets` at ingest, so no secret is copied into the store. Plan 2's gate redacts `KindSet::All` at export, with the preview. Replacement text: `[REDACTED:<kind>]`, kind in snake_case.

- [ ] **Step 1: Write the failing redaction tests** (a must-redact table and a must-not table)

```rust
#[test] fn redacts_secrets() {
    for (input, kind) in [
        ("key sk-test0000000000000000000000 here", "api_key"),
        (&format!("ghp_{}", "a".repeat(36)), "github_token"),
        ("AKIAABCDEFGHIJKLMNOP", "aws_key"),
        ("eyJhbGciOi.eyJzdWIiOi.c2lnbmF0dXJl", "jwt"),
        ("-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n-----END OPENSSH PRIVATE KEY-----", "private_key"),
    ] { let (out, hits) = r.redact(input, KindSet::Secrets); assert!(out.contains(&format!("[REDACTED:{kind}]"))); assert_eq!(hits.len(), 1); }
}
#[test] fn secrets_set_keeps_emails_all_set_redacts_them() {}
#[test] fn does_not_redact_normal_text() {
    for input in ["2026-12-06T10:12:00Z", "version 1.85.0", "sk-learn is a library", "port 127.0.0.1:8080",
                  "uuid c9c635f8-da12-4ed7-bd23-d5e628678188", "call +1 later"] {
        let (out, hits) = r.redact(input, KindSet::All); assert_eq!(out, input); assert!(hits.is_empty());
    }
}
#[test] fn custom_rule_is_a_secret() { /* with_rule("ticket", r"TCK-\d{6}") redacts "TCK-123456" under KindSet::Secrets */ }
```

- [ ] **Step 2: Write the failing clean tests**

```rust
#[test] fn basic_session_turns_snapshot() { insta::assert_yaml_snapshot!(turns_of("basic")); }
#[test] fn thinking_is_dropped() { /* no turn text contains the fixture's thinking text */ }
#[test] fn tool_use_becomes_one_summary_line() {
    // a turn with role ToolSummary and text "ran `Bash`: `diskutil info /`"
}
#[test] fn tool_results_make_no_turns_unless_error() { /* error result -> ToolSummary "tool error: <first line>" */ }
#[test] fn same_message_id_merges_into_one_assistant_turn() { /* text parts joined with "\n\n" */ }
#[test] fn parents_skip_dropped_records() {
    // the assistant text after the attachment has parent == the previous kept turn, not the attachment uuid
}
#[test] fn secret_in_user_text_is_redacted() { /* basic fixture: "[REDACTED:api_key]" present, "sk-test" absent */ }
#[test] fn session_meta() {
    // id "cc:1111...", title "Disk check", models ["<fixture model>"], turns == turns.len(),
    // started/ended == min/max ts, folder == first cwd, status Ok, leaf maps to a kept turn id
}
#[test] fn status_partial_above_five_percent() { /* RawSession with total 100, bad 6 -> Partial; bad 5 -> Ok */ }
```

- [ ] **Step 3: Run** `cargo test -p carryover-clean`. Expected: FAIL.
- [ ] **Step 4: Implement.** Rules the tests do not fully fix:
  - Tool summary text: `` ran `<name>`: `<arg>` `` where `<arg>` is `input.command` for `Bash`, `input.file_path` for `Read`/`Edit`/`Write`, else the first string field of `input`; cut to 80 chars with `…`. No string field: `` ran `<name>` ``.
  - Error result text: `tool error: ` + first line of the result, cut to 80 chars.
  - Re-parenting: for each kept turn, walk `raw.parents` upward until an ID that maps to a kept turn, or `None`. Merged records map to the turn of the first record of their `message.id`. A tool summary turn's parent is its assistant turn.
  - `leaf`: map `raw.leaf` through the same walk.
  - Built-in patterns: ApiKey `sk-[A-Za-z0-9_-]{20,}`, GithubToken `gh[pousr]_[A-Za-z0-9]{36}`, AwsKey `AKIA[0-9A-Z]{16}`, Jwt `eyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+`, PrivateKey `(?s)-----BEGIN [A-Z ]*PRIVATE KEY-----.*?-----END [A-Z ]*PRIVATE KEY-----`, Email `[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}`, Phone `\+\d{1,3}[\s-]?\d{3,4}[\s-]?\d{3,4}[\s-]?\d{0,4}` (needs a leading `+` and at least 9 digits).
- [ ] **Step 5: Run** `cargo test -p carryover-clean`, review and accept the snapshot (`cargo insta review`). Expected: PASS.
- [ ] **Step 6: Commit.** `git commit -m "feat(clean): turns, tool summaries, re-parenting, secret redaction"`

---

### Task 5: `store` crate

**Files:**
- Create: `crates/store/src/lib.rs`, `crates/store/src/schema.sql`, `crates/store/src/files.rs`
- Test: `crates/store/tests/store.rs`

**Interfaces:**
- Consumes: `Session`, `Turn`, `SessionId`, `Manifest`, `FORMAT_VERSION`, `check_version` (Task 1).
- Produces:
  - `pub struct Store` with `Store::open(root: &Path) -> Result<Store, StoreError>` and `Store::home() -> PathBuf` (`CARRYOVER_HOME` or `$HOME/.carryover`)
  - `pub enum Upsert { Written, Unchanged }`
  - `fn upsert_session(&mut self, s: &Session, turns: &[Turn]) -> Result<Upsert, StoreError>`
  - `fn session(&self, id: &SessionId) -> Result<Option<(Session, Vec<Turn>)>, StoreError>`
  - `fn list_sessions(&self) -> Result<Vec<Session>, StoreError>` (newest `ended` first)
  - `pub struct SearchHit { pub session: SessionId, pub title: Option<String>, pub turn: String, pub snippet: String }`
  - `fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>, StoreError>`
  - `fn mark_source_missing(&mut self, present: &[SessionId], app: &str) -> Result<u32, StoreError>` (marks every stored session of `app` not in `present`; returns the count)
  - `fn facts_pending(&self) -> Result<Vec<SessionId>, StoreError>` (Plan 3 consumes it)
  - `fn set_last_pull(&mut self, app: &str, path: &str, at: DateTime<Utc>) -> Result<(), StoreError>` (adds or updates the `sources` entry in `manifest.json`, atomic write)
- Layout on disk: `manifest.json`, `sessions.jsonl`, `sessions/<file_stem>.jsonl`, `index.sqlite`, `.metadata_never_index`, `.lock`.
- SQLite: `PRAGMA journal_mode=WAL`. Tables: `sessions(id PRIMARY KEY, json, source_hash, ended, facts_pending INTEGER)`, `turns_fts` (FTS5: `session UNINDEXED, turn UNINDEXED, text`).

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn open_creates_layout_with_0700() { /* tempdir/"home": dir mode & 0o777 == 0o700; manifest has format_version 1; .metadata_never_index exists */ }
#[test] fn open_rejects_newer_format() { /* write manifest with format_version 2, open -> Err(StoreError::Format(..)) */ }
#[test] fn upsert_writes_then_is_unchanged() { /* first Written, same hash Unchanged */ }
#[test] fn upsert_rewrites_when_hash_changes() { /* new hash + extra turn: Written; session() returns the new turn count */ }
#[test] fn session_file_uses_safe_stem() { /* sessions/cc_<uuid>.jsonl exists */ }
#[test] fn sessions_index_matches_db() { /* sessions.jsonl has one line per stored session */ }
#[test] fn search_finds_turn_text() { /* "diskutil" -> one hit with session id and turn id */ }
#[test] fn unicode_round_trip() { /* turn text "తెలుగు 🚀 中文" comes back byte-equal from session() */ }
#[test] fn rewrite_replaces_fts_rows() { /* after rewrite, old-only word gives no hit */ }
#[test] fn marks_missing_sources() { /* store a, b; mark_source_missing([a]) -> 1, b.status == SourceMissing */ }
#[test] fn parallel_upserts_do_not_corrupt() { /* two threads, each opens Store on same root and upserts 20 sessions; final list has 40 */ }
#[test] fn crash_during_write_keeps_old_file() {
    // write session v1; make sessions/ read-only (chmod 0o500); upsert v2 -> Err; v1 file still parses and equals v1
}
#[test] fn new_session_is_facts_pending() {}
#[test] fn last_pull_updates_manifest() { /* set_last_pull("claude-code", p, t) twice: manifest has one source entry with last_pull == second t */ }
```

- [ ] **Step 2: Run** `cargo test -p carryover-store`. Expected: FAIL.
- [ ] **Step 3: Implement.** Writes: `tempfile::NamedTempFile::new_in(<same dir>)`, write, `sync_all`, `persist`. `upsert_session` takes an exclusive `fd-lock` on `.lock` for its whole run, compares `source_hash`, writes the session file, replaces the row and its FTS rows in one SQLite transaction, then rewrites `sessions.jsonl` from the `sessions` table. Search: FTS5 `MATCH` with the query quoted as one phrase per word (so user input is never FTS syntax), `snippet(turns_fts, 2, '[', ']', '…', 12)`.
- [ ] **Step 4: Run** `cargo test -p carryover-store`. Expected: PASS.
- [ ] **Step 5: Commit.** `git commit -m "feat(store): local store with atomic files, FTS5 index and lock"`

---

### Task 6: `carryover` CLI: `pull`, `search`, `show`

**Files:**
- Create: `crates/cli/src/main.rs`, `crates/cli/src/pull.rs`, `crates/cli/src/log.rs`
- Test: `crates/cli/tests/cli.rs`

**Interfaces:**
- Consumes: `ClaudeCode`, `SourceAdapter`, `source_session` (Task 3); `clean`, `Redactor::builtin` (Task 4); `Store` (Task 5); `main_thread` (Task 1).
- Produces:
  - `pub struct PullReport { pub written: u32, pub unchanged: u32, pub partial: u32, pub skipped: u32, pub missing: u32 }`
  - `pub fn pull_one(store: &mut Store, adapter: &ClaudeCode, s: &SourceSession) -> Result<Upsert, anyhow::Error>`
  - `pub fn pull_all(store: &mut Store, adapter: &ClaudeCode) -> Result<PullReport, anyhow::Error>`
  - `pub fn log_event(home: &Path, event: &str, fields: &[(&str, &str)])` (appends one JSON line to `logs/carryover.log`; fields are IDs, counts and error kinds only)
  - Commands:
    - `carryover pull --all` prints `written N, unchanged N, partial N, skipped N, missing N`
    - `carryover pull --session <source_id>`
    - `carryover search <query> [--limit 20]` prints `<session id>  <title>  <snippet>` per hit
    - `carryover show <session id> [--all-branches] [--json]` prints the main thread as `[<role>] <text>`; `--all-branches` prints every turn in time order; `--json` prints `Turn` JSON lines

- [ ] **Step 1: Write the failing tests** (`assert_cmd`, with `CARRYOVER_HOME` and `CARRYOVER_CLAUDE_ROOT` set to temp copies of the fixtures)

```rust
#[test] fn pull_all_reports_counts() { /* stdout contains "written 3, unchanged 0, partial 0, skipped 1, missing 0" */ }
#[test] fn second_pull_is_unchanged() { /* "written 0, unchanged 3" */ }
#[test] fn pull_all_sets_last_pull() { /* manifest.json sources[0].app == "claude-code" and last_pull is set */ }
#[test] fn deleted_source_is_missing_not_deleted() { /* remove one fixture, pull --all: "missing 1"; show still works */ }
#[test] fn pull_one_session() { /* pull --session 1111...: one session in store */ }
#[test] fn search_prints_session_and_snippet() { /* "diskutil" -> line starts with "cc:1111" */ }
#[test] fn show_prints_main_thread_only() { /* branch fixture: sidechain branch text absent; with --all-branches present */ }
#[test] fn show_unknown_id_fails_cleanly() { /* exit code 1, stderr "no session cc:nope" */ }
#[test] fn log_has_no_session_text() { /* after pull, logs/carryover.log does not contain any fixture text word, e.g. "diskutil" */ }
```

- [ ] **Step 2: Run** `cargo test -p carryover-cli`. Expected: FAIL.
- [ ] **Step 3: Implement** with clap derive. Exit code 1 and one stderr line on any error.
- [ ] **Step 4: Run** `cargo test -p carryover-cli`. Expected: PASS.
- [ ] **Step 5: Commit.** `git commit -m "feat(cli): pull, search and show"`

---

### Task 7: Stop hook: `carryover hook stop` and `carryover hook install`

**Files:**
- Create: `crates/cli/src/hook.rs`
- Test: `crates/cli/tests/hook.rs`

**Interfaces:**
- Consumes: `pull_one`, `log_event` (Task 6); `source_session` (Task 3).
- Produces:
  - `carryover hook stop`: reads the Claude Code hook JSON from stdin (`session_id`, `transcript_path`, other fields ignored), checks that `transcript_path` is inside the Claude root, runs `pull_one`. Always exits 0. Any error goes to `log_event("hook_error", [("session", id), ("kind", kind)])`.
  - `carryover hook install [--write]`: without `--write`, prints the JSON to add. With `--write`, merges into `~/.claude/settings.json` (override with env `CARRYOVER_CLAUDE_SETTINGS`) and first writes a backup `settings.json.carryover-backup`.
  - `pub fn merge_stop_hook(settings: serde_json::Value, command: &str) -> serde_json::Value`
  - Hook entry: `{"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "<absolute path to carryover> hook stop", "timeout": 5}]}]}}`

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn hook_stop_pulls_the_session() { /* stdin {"session_id":"1111...","transcript_path":"<fixture path>"}: exit 0, session in store */ }
#[test] fn hook_stop_exits_zero_on_bad_stdin() { /* stdin "not json": exit 0, log has "hook_error" */ }
#[test] fn hook_stop_exits_zero_with_broken_store() { /* CARRYOVER_HOME is a regular file: exit 0 */ }
#[test] fn hook_stop_rejects_path_outside_claude_root() { /* transcript_path "/etc/passwd": exit 0, nothing stored, log "outside_root" */ }
#[test] fn hook_stop_finishes_within_two_seconds() { /* another process holds .lock; hook returns in < 2 s, log "lock_timeout" */ }
#[test] fn merge_keeps_existing_stop_hooks() {
    // settings with an existing Stop hook command "log-activity.sh" and a PreToolUse hook:
    // after merge both remain, and the carryover command is present once
}
#[test] fn merge_is_idempotent() { /* merging twice gives the same Value as merging once */ }
#[test] fn install_refuses_invalid_json() { /* settings file "{ not json": exit 1, file unchanged, no backup written */ }
#[test] fn install_without_write_changes_nothing() {}
```

- [ ] **Step 2: Run** `cargo test -p carryover-cli --test hook`. Expected: FAIL.
- [ ] **Step 3: Implement.** Lock wait for the hook: try the store lock for up to 1.5 s (poll every 50 ms), then log `lock_timeout` and exit 0. `merge_stop_hook` appends a new matcher group only if no `Stop` hook command already ends with `carryover hook stop`.
- [ ] **Step 4: Run** `cargo test -p carryover-cli`. Expected: PASS.
- [ ] **Step 5: Commit.** `git commit -m "feat(cli): Stop hook and safe settings merge"`

---

### Task 8: Real-data check, README and manual run

**Files:**
- Create: `crates/cli/tests/real_data.rs`, `README.md`

**Interfaces:**
- Consumes: the CLI from Tasks 6 and 7.

- [ ] **Step 1: Write the ignored real-data test**

```rust
#[test] #[ignore] fn real_claude_code_sessions_parse() {
    // CARRYOVER_HOME = tempdir, CARRYOVER_CLAUDE_ROOT unset (real ~/.claude/projects)
    // pull --all succeeds; for every stored session: bad_lines*100 <= total_lines*5 (status != Partial),
    // title.is_some(), main_thread(...) is not empty
}
```

- [ ] **Step 2: Run** `cargo test -p carryover-cli --test real_data -- --ignored` on the Mac. Expected: PASS. If a session fails, add a synthetic fixture with the same shape to Task 2's set and fix the adapter or cleaner. Never commit real content.
- [ ] **Step 3: Write `README.md`:** what it does, install, `pull` / `search` / `show` / `hook install`, the store location, and this acceptable-use text: "For moving your own history between assistants. Do not use exported data to train models. The provider terms forbid it." Also this line: "Not for protected health information (PHI). Carryover is not HIPAA compliant, and the providers you export to may not sign a BAA."
- [ ] **Step 4: Manual run.** `cargo install --path crates/cli`, `carryover pull --all`, `carryover hook install --write`, end one Claude Code session, then `carryover show <its id>`. Expected: the session shows with its title, and `~/.claude/settings.json` still has the existing Stop hook.
- [ ] **Step 5: Commit.** `git commit -m "docs: README, acceptable use, real-data check"`
