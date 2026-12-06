# Carryover Plan 2: Gate, Local UI and MCP Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Let another model get up to 3 sessions from the store, only after you approve them in a local UI, through an MCP server or a paste pack, with every export in an audit log.

**Architecture:** A new `gate` crate owns the request lifecycle (suggest, approve, block, expire, fetch) and renders the export text. Requests and the audit log live in `index.sqlite`, so the MCP process (`carryover mcp`, stdio) and the UI process (`carryover ui`, 127.0.0.1) share them without IPC. The UI is a small `axum` server with plain HTML forms. The MCP server is a small hand-written JSON-RPC loop over stdio.

**Tech Stack:** Plan 1 stack, plus `axum` 0.8 and `tokio` (features `rt`, `net`, `macros`, `signal`) in the `ui` crate only. Dev: `tower` (feature `util`) and `http-body-util` for in-process HTTP tests. No other new dependency.

**Spec:** `docs/superpowers/specs/2026-12-06-carryover-design.md`
**Also:** `docs/superpowers/plans/plan-1-followups.md` (section "Before Plan 2 export" is Tasks 1-2 here).

**Changes from the spec (for review):**
- **No `rmcp`.** MCP over stdio is newline-delimited JSON-RPC with 5 methods. A 200-line loop has fewer dependencies (spec §8: "Few dependencies") and keeps tokio out of the MCP path.
- **No htmx.** Plain HTML forms with POST and redirect. The UI then needs no JavaScript, and the CSP is `default-src 'none'`. Vendoring htmx would also need a download.
- **`carryover pack <ids>`** opens the UI export page with the IDs filled in. It does not print a pack, because every export needs approval in the UI (rule 3).

## Global Constraints

- Every crate root has `#![forbid(unsafe_code)]`. Edition 2024, `rust-version.workspace = true` (1.89).
- At most 3 sessions per export (`MAX_SESSIONS = 3`). The gate enforces it, not the UI.
- Every export needs approval in the UI. MCP requests wait for it. A paste pack is approved by the user's own click in the UI.
- Before approval nothing leaves: no titles, no search results, no facts, no counts. `request_context` returns only the request ID and a fixed instruction.
- Requests expire 10 minutes after they are created (`REQUEST_TTL`). Approved content can be fetched for 10 minutes after the decision (`FETCH_TTL`), then it is deleted.
- Fail closed: if any gate step fails (missing session file, redaction check), the request is `blocked` and nothing is sent.
- Export redaction uses `KindSet::All` (secrets, emails, phone numbers). The text you preview is byte for byte the text that is sent.
- Network: the UI binds `127.0.0.1` only. MCP is stdio only. No HTTP client crate anywhere. `deny.toml` allows `hyper` only as a dependency of `axum`.
- Logs and the audit log hold IDs, counts, hashes and error kinds only, never session text, titles or queries.
- Private sessions never appear as suggestions.
- All committed test data is synthetic. Tests use tempdirs through `CARRYOVER_HOME` and `CARRYOVER_CLAUDE_ROOT`. Never touch `~/.claude` or `~/.carryover`.
- Verify with `cargo test --workspace --locked && cargo clippy --workspace --all-targets --locked -- -D warnings && cargo fmt --check`.
- Commits: no Co-Authored-By trailer.

## Review Focus

1. **The user's real store was made by Plan 1.** Its `sessions` table has no new columns. Expected: `Store::open` migrates it in place and keeps every row. Test in Task 2 (`opens_plan1_store_and_migrates`).
2. **Session text with HTML** (`<script>`, `"><img src=x onerror=…>`) shown in the UI. Expected: shown as text, never run. Test in Task 6 (`session_text_is_escaped`).
3. **A model that asks too much:** a prompt-injected client calls `request_context` in a loop, sends a 5 MB line, or asks for another client's request ID. Expected: at most 5 pending requests per client, lines over 1 MiB are refused, request IDs are random and unguessable. Tests in Task 5.
4. **The session changes between preview and approval** (the Stop hook pulls while the tab is open). Expected: approval is refused with "changed, preview again" and nothing is stored to send. Test in Task 7 (`approve_refuses_changed_preview`).
5. **Approval after expiry:** the user leaves the tab open for 15 minutes, then clicks Approve. Expected: refused as not pending, nothing sent. Test in Task 4 (`approve_after_expiry_is_refused`).

---

### Task 1: Redaction fixes before export

**Files:**
- Modify: `crates/clean/src/redact.rs`, `crates/clean/src/lib.rs`
- Test: `crates/clean/tests/redact.rs`, `crates/clean/tests/clean.rs`

**Interfaces:**
- Produces: `pub const CLEAN_VERSION: u32 = 2;` in `carryover_clean` (Plan 1 output counts as version 1; bump it whenever cleaning or redaction changes). `clean(raw, app, prefix, source_hash, redactor)`: new `app: &str` parameter after `raw`, used for `Session.app`.

- [ ] **Step 1: Write failing tests** in `crates/clean/tests/redact.rs`, added to the existing must / must-not tables:

```rust
// must redact as Phone (KindSet::All)
"+91 98765 43210", "+91-98765-43210", "+919876543210", "+1 415 555 0199", "+44 20 7946 0958",
// must not redact (KindSet::All)
"v1.2.3", "2026-12-06", "+5 points", "port 8080", "+3 tests passed",

#[test]
fn private_key_without_end_is_redacted() {
    let t = "key:\n-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA\nQUJDREVGR0hJSktMTU5PUA==\n";
    let (out, hits) = Redactor::builtin().redact(t, KindSet::Secrets);
    assert!(!out.contains("b3BlbnNz") && !out.contains("QUJDREVG"), "{out}");
    assert_eq!(hits[0].kind, RedactKind::PrivateKey);
}
```

In `crates/clean/tests/clean.rs`: `clean_sets_app_from_argument` asserts `clean(&raw, "test-app", "cc", "h", &r).0.app == "test-app"`.
- [ ] **Step 2: Run** `cargo test -p carryover-clean`. Expected: the new cases FAIL.
- [ ] **Step 3: Implement.** Phone: a `+` and 1-3 digit country code, then digit groups split by one space or `-`, 9-15 digits in total (keep the existing digit-count post-filter). Private key: an END line is optional. Without it, the match runs over the base64 body lines (`[A-Za-z0-9+/=\r\n]`) up to the first other character. Add `app` to `clean` and pass `adapter.app()` at every call site (`crates/cli/src/pull.rs`).
- [ ] **Step 4: Run** `cargo test --workspace`. Expected: PASS. If an insta snapshot changes, accept it only when the diff is the intended one.
- [ ] **Step 5: Commit** `fix(clean): Indian phone format, private key without END line, app from adapter`

---

### Task 2: Store migration, private flag, re-clean, session ID check

**Files:**
- Modify: `crates/format/src/ids.rs`, `crates/format/src/lib.rs`, `crates/store/src/lib.rs`, `crates/store/src/schema.sql`, `crates/cli/src/pull.rs`, `crates/cli/src/main.rs`
- Test: `crates/format/tests/format.rs`, `crates/store/tests/store.rs`, `crates/cli/tests/cli.rs`

**Interfaces:**
- Produces:
  - `SessionId::parse(s: &str) -> Result<SessionId, FormatError>`. Valid: `^[a-z]{1,8}:[A-Za-z0-9-]{1,64}$`. Write the check by hand (format has no regex dependency). `Deserialize` goes through `parse` (`#[serde(try_from = "String")]`). New `FormatError::BadSessionId`.
  - `Store::root(&self) -> &Path`.
  - `Store::upsert_session(&mut self, s: &Session, turns: &[Turn], clean_version: u32) -> Result<Upsert, StoreError>`. Same hash and same clean version: unchanged (status-only update as today). Different clean version: written again.
  - `Store::set_private(&self, id: &SessionId, private: bool) -> Result<bool, StoreError>` (false if no such session). `private` lives in its own column. Every read (`session`, `list_sessions`, `sessions.jsonl`) takes `Session.private` from the column, so an upsert never resets it.
- Schema: `sessions` gains `private INTEGER NOT NULL DEFAULT 0` and `clean_version INTEGER NOT NULL DEFAULT 1`. `open` adds missing columns with `ALTER TABLE` after checking `PRAGMA table_info(sessions)`.

- [ ] **Step 1: Write failing tests:**

```rust
// format
#[test] fn parse_accepts_store_ids() { assert!(SessionId::parse("cc:c9c635f8-da12-4ed7-bd23-d5e628678188").is_ok()); }
#[test] fn parse_rejects_paths() {
    for bad in ["cc:../x", "cc:a/b", "../cc:a", "cc:", "CC:a", "cc:a b", "cc:a:b", &format!("cc:{}", "a".repeat(65))] {
        assert!(SessionId::parse(bad).is_err(), "{bad}");
    }
}
#[test] fn deserialize_rejects_bad_id() { assert!(serde_json::from_str::<SessionId>("\"cc:../x\"").is_err()); }

// store
#[test] fn private_survives_upsert() // set_private(true); upsert same session with a new hash; session().private == true and sessions.jsonl line has "private":true
#[test] fn new_clean_version_rewrites() // upsert v1 → Written; same hash v1 → Unchanged; same hash v2 → Written
#[test] fn opens_plan1_store_and_migrates() // create index.sqlite with the Plan 1 `sessions` DDL and one row; Store::open; the row is listed with private=false; a second open is a no-op
#[test] fn set_private_unknown_is_false()
```

CLI: `pull_logs_to_store_root` runs a failing pull with `CARRYOVER_HOME=<tmp>` and asserts `<tmp>/logs/carryover.log` exists.
- [ ] **Step 2: Run** `cargo test --workspace`. Expected: FAIL (missing functions).
- [ ] **Step 3: Implement.** `pull_one_by` passes `carryover_clean::CLEAN_VERSION`. `pull` logs to `store.root()`, not `Store::home()`. `main.rs` prints `pulled {id}` from the stored session ID, not `cc:` plus the source ID.
- [ ] **Step 4: Run** the full verify command. Expected: PASS.
- [ ] **Step 5: Commit** `feat(store): migrate schema, keep private flag, re-clean on cleaner change, check session ids`

---

### Task 3: Store tables for requests, audit and facts

**Files:**
- Modify: `crates/format/src/lib.rs`, `crates/store/src/schema.sql`
- Create: `crates/store/src/requests.rs` (as `impl Store` methods)
- Test: `crates/store/tests/requests.rs`

**Interfaces:**
- Produces in `carryover_format` (serde, JsonSchema, also added to `json_schema()`):
  - `enum RequestStatus { Pending, Approved, Blocked, Expired }` (snake_case).
  - `struct Request { id: String, client: String, reason: String, query: String, sessions: Vec<SessionId>, status: RequestStatus, created: DateTime<Utc>, decided: Option<DateTime<Utc>>, sent_hash: Option<String> }`. This matches the spec's approvals record.
  - `struct AuditEvent { ts: DateTime<Utc>, request: Option<String>, event: String, detail: String }`.
- Produces on `Store`. None of these take the `.lock` file: they touch SQLite only, and SQLite serialises them.
  - `insert_request(&self, r: &Request) -> Result<(), StoreError>`
  - `request(&self, id: &str) -> Result<Option<Request>, StoreError>`
  - `requests(&self, status: Option<RequestStatus>, limit: usize) -> Result<Vec<Request>, StoreError>`, newest first
  - `pending_count(&self, client: &str) -> Result<usize, StoreError>`
  - `decide(&self, id: &str, status: RequestStatus, sessions: &[SessionId], content: Option<&str>, sent_hash: Option<&str>, at: DateTime<Utc>) -> Result<bool, StoreError>`. One `UPDATE … WHERE id = ? AND status = 'pending'`. Returns false when it was not pending.
  - `set_status(&self, id: &str, status: RequestStatus) -> Result<(), StoreError>`. Sets `content` to NULL unless status is `Approved`.
  - `request_content(&self, id: &str) -> Result<Option<String>, StoreError>`
  - `audit(&self, e: &AuditEvent) -> Result<(), StoreError>`; `audit_log(&self, limit: usize) -> Result<Vec<AuditEvent>, StoreError>`, newest first
  - `insert_fact(&self, f: &Fact) -> Result<(), StoreError>` (Plan 3 fills facts; Plan 2 uses it in tests)
  - `facts_for(&self, ids: &[SessionId]) -> Result<Vec<Fact>, StoreError>`: active facts whose `source.session` is in `ids`, oldest first
- Schema:

```sql
CREATE TABLE IF NOT EXISTS requests (id TEXT PRIMARY KEY, client TEXT NOT NULL, status TEXT NOT NULL,
    created TEXT NOT NULL, json TEXT NOT NULL, content TEXT);
CREATE TABLE IF NOT EXISTS audit (seq INTEGER PRIMARY KEY AUTOINCREMENT, ts TEXT NOT NULL,
    request TEXT, event TEXT NOT NULL, detail TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS facts (id TEXT PRIMARY KEY, session TEXT NOT NULL, status TEXT NOT NULL, json TEXT NOT NULL);
```

- [ ] **Step 1: Write failing tests:** `request_round_trip`, `decide_only_once` (second `decide` returns false and the first decision stays), `blocked_clears_content` (`set_status(Blocked)` after an approval makes `request_content` None), `pending_count_per_client`, `audit_newest_first`, `facts_for_filters_session_and_status`, `two_stores_share_requests` (two `Store::open` on one root: one inserts, the other reads it).
- [ ] **Step 2: Run** `cargo test -p carryover-store --test requests`. Expected: FAIL.
- [ ] **Step 3: Implement** in `requests.rs`. The `json` column holds the whole `Request`. `status` and `client` are copies for queries, updated in the same statement.
- [ ] **Step 4: Run** the full verify command. Expected: PASS.
- [ ] **Step 5: Commit** `feat(store): requests, audit log and facts tables`

---

### Task 4: `gate` crate (request lifecycle and export text)

**Files:**
- Create: `crates/gate/Cargo.toml`, `crates/gate/src/lib.rs`, `crates/gate/src/pack.rs`, `crates/gate/src/random.rs`
- Modify: `Cargo.toml` (workspace member)
- Test: `crates/gate/tests/gate.rs`, `crates/gate/tests/pack.rs`, `crates/gate/tests/snapshots/`

**Interfaces:**
- Consumes: Store API from Tasks 2-3, `main_thread`, `Redactor`, `KindSet::All`.
- Produces in `carryover_gate`:
  - Constants: `MAX_SESSIONS = 3`, `REQUEST_TTL = 10 min`, `FETCH_TTL = 10 min`, `MAX_QUERY_CHARS = 500`, `MAX_REASON_CHARS = 500`, `MAX_PENDING_PER_CLIENT = 5`, `MAX_PACK_CHARS = 200_000`.
  - `random_hex(bytes: usize) -> std::io::Result<String>`: reads `/dev/urandom`. Request IDs are `r_` plus `random_hex(8)` (16 hex characters).
  - `sanitize_client(name: &str) -> String`: keeps `[A-Za-z0-9._-]`, at most 64 characters. Empty gives `"unknown"`.
  - `struct PackOptions { include_sidechain: bool }` (Default: false).
  - `struct Preview { text: String, hash: String /* "sha256:<hex>" of text */, redactions: usize, omitted_turns: usize }`.
  - `enum Fetch { Pending, Blocked, Expired, Approved(String) }`.
  - `enum GateError { TooLong, TooManyPending, TooMany, Empty, UnknownSession(String), UnknownRequest, NotPending, Changed, RedactionCheck, Store(#[from] StoreError), Io(#[from] io::Error) }` (thiserror). Messages never hold session text.
  - `struct Gate<'a>`: `Gate::new(store: &'a Store, redactor: Redactor) -> Gate<'a>`. It uses `Utc::now()`. Tests make old requests by writing back-dated `created` / `decided` values through the store (`insert_request`, `decide`), so no clock argument is needed.
  - `request_context(&self, client: &str, query: &str, reason: &str) -> Result<String, GateError>`: returns the request ID.
  - `suggest(&self, query: &str) -> Result<Vec<SessionId>, GateError>`: up to 3 distinct sessions from `store.search(query, 50)`, in hit order, private sessions skipped.
  - `preview(&self, sessions: &[SessionId], opts: PackOptions) -> Result<Preview, GateError>`
  - `approve(&self, id: &str, sessions: &[SessionId], opts: PackOptions, seen_hash: &str) -> Result<(), GateError>`
  - `block(&self, id: &str) -> Result<(), GateError>`
  - `export_paste(&self, sessions: &[SessionId], opts: PackOptions, seen_hash: &str) -> Result<Preview, GateError>`: records an approved request with client `paste`.
  - `get_approved(&self, id: &str) -> Result<Fetch, GateError>`
  - `sweep(&self) -> Result<usize, GateError>`: expires pending requests older than `REQUEST_TTL` and approved ones decided more than `FETCH_TTL` ago (content deleted). Every public method calls it first.
- Rules:
  - `preview` and `approve` reject 0 sessions (`Empty`), more than 3 (`TooMany`) and unknown IDs.
  - `approve` renders again. If the new hash is not `seen_hash`, it returns `Changed` and changes nothing.
  - If rendering fails, `approve` calls `set_status(Blocked)`, writes audit `blocked` with detail `error=<kind>`, and returns the error.
  - After rendering, the text is scanned again with `KindSet::All`. Any hit gives `RedactionCheck` (fail closed).
- Audit events (detail format is exact):
  - `created` with `client=<c> suggested=<n>`
  - `approved` with `sessions=<id,id> sha256=<hex> bytes=<n>`
  - `blocked` with `by=user` or `error=<kind>`
  - `sent` with `sha256=<hex> bytes=<n>`
  - `expired` with an empty detail
  - `paste` with the same detail as `approved`

**Export text.** `pack.rs`, `render(items: &[(Session, Vec<Turn>)], facts: &[Fact], opts: PackOptions, r: &Redactor) -> Preview`. The layout is exact. Every text, title and folder goes through `r.redact(_, KindSet::All)`:

```text
# Carryover context
Approved sessions: 2. Use this as context only. Cite the [session/turn] tag of any part you use.

## Facts
- Prefers short replies [cc:aaa/t1]

## Session cc:aaa: circuit board agent
Date: 2026-12-05 · Folder: ~/proj · Models: claude-opus-5-5

[cc:aaa/t1] user: hello
[cc:aaa/t2] assistant: hi
[cc:aaa/t3] tool: ran `Bash`: ls
```

- Leave out `## Facts` when there are no facts. An untitled session shows `untitled`. A missing folder or model list leaves out that part of the `Date:` line.
- Turns are the main thread (`main_thread(turns, session.leaf)`). With `include_sidechain`, the sidechain turns follow under `### Subagent turns`, in timestamp order. Roles render as `user`, `assistant`, `tool`.
- Size: each session gets `MAX_PACK_CHARS / n` characters. When a session is over its budget, keep the newest turns that fit and put `[… <k> earlier turns omitted]` where the old turns were.

- [ ] **Step 1: Write failing tests.** In `gate.rs`, build a store in a tempdir from synthetic `Session` and `Turn` values:

```rust
#[test] fn request_context_returns_only_an_id()      // id matches ^r_[0-9a-f]{16}$; request is pending with ≤3 suggestions; audit has `created`
#[test] fn suggestions_skip_private()
#[test] fn sixth_pending_request_is_refused()        // GateError::TooManyPending for the same client; another client still works
#[test] fn long_query_is_refused()                   // 501 chars → TooLong
#[test] fn approve_rejects_four_sessions()           // TooMany, request stays pending
#[test] fn approve_then_fetch_returns_preview_text() // get_approved == Fetch::Approved(preview.text); audit has `approved` then `sent` with the same sha256
#[test] fn approve_refuses_wrong_seen_hash()         // Changed, still pending, no content stored
#[test] fn approve_after_expiry_is_refused()         // request inserted with created = now - 11 min → approve gives NotPending; get_approved → Expired
#[test] fn fetch_after_fetch_ttl_is_expired()        // store.decide(.., at = now - 11 min) → get_approved is Expired and request_content is None
#[test] fn missing_session_file_blocks()             // delete sessions/<stem>.jsonl → approve errors; request status Blocked; audit `blocked error=store`
#[test] fn blocked_request_fetches_blocked()
#[test] fn unknown_request_id()                      // UnknownRequest
#[test] fn audit_never_holds_text()                  // after a full flow, no audit detail contains any title, query or turn text from the fixtures
```

In `pack.rs`, use insta snapshots: `pack_two_sessions_with_facts`, `pack_untitled_no_folder`, `pack_sidechain_included`. Also `pack_redacts_email_and_phone`, so the output holds `[REDACTED:email]` and `[REDACTED:phone]`, and `pack_truncates_oldest_turns`, where 3 sessions each over budget give one `omitted` line per session and the newest turn kept.
- [ ] **Step 2: Run** `cargo test -p carryover-gate`. Expected: FAIL.
- [ ] **Step 3: Implement.** `Gate` holds `&Store`, so all methods take `&self`.
- [ ] **Step 4: Run** the full verify command and review new snapshots by eye. Expected: PASS.
- [ ] **Step 5: Commit** `feat(gate): approval lifecycle, 3-session limit, expiry, export text`

---

### Task 5: MCP server (`carryover mcp`)

**Files:**
- Create: `crates/mcp/Cargo.toml`, `crates/mcp/src/lib.rs`
- Modify: `Cargo.toml`, `crates/cli/src/main.rs` (subcommand `mcp`)
- Test: `crates/mcp/tests/mcp.rs`

**Interfaces:**
- Consumes: `Gate` (Task 4).
- Produces: `pub fn serve<R: BufRead, W: Write>(input: R, output: W, gate: &Gate) -> std::io::Result<()>`, and `pub struct Server` with `handle(&mut self, gate: &Gate, line: &str) -> Option<serde_json::Value>` (None for notifications).
- Protocol: JSON-RPC 2.0, one message per line on stdin and stdout. Nothing else goes to stdout. Methods:
  - `initialize`. Result: `{"protocolVersion": <v>, "capabilities": {"tools": {}}, "serverInfo": {"name": "carryover", "version": <crate version>}}`. `<v>` is the client's requested version if it is one of `2025-11-25`, `2025-06-18`, `2025-03-26`, `2024-11-05`, else `2025-11-25`. Keep `sanitize_client(params.clientInfo.name)` as the client name.
  - `ping` gives `{}`. `tools/list` gives the two tools below. `tools/call` runs one.
  - A message with no `id` gets no reply. Unknown method: error `-32601`. Bad JSON: `-32700` with `"id": null`. Bad params or unknown tool: `-32602`. A line over 1 MiB: `-32600`, and the line is skipped without parsing.
  - Tools. Both have `inputSchema` type `object` with all properties required and type `string`:
    - `request_context(query, reason)`. Description: `Ask the user to share up to 3 past sessions as context. Returns a request id at once. The user approves in the Carryover UI.`
    - `get_approved(request_id)`. Description: `Get the approved context for a request: the text, or pending, blocked or expired.`
  - Tool results are `{"content": [{"type": "text", "text": <t>}], "isError": <bool>}`.
    - `request_context` success text (exact): `pending <id>\nThe user must approve this request in the Carryover UI (run: carryover ui). Call get_approved with this request_id in about a minute.`
    - `get_approved` text: `pending`, `blocked`, `expired`, or the approved text.
    - A `GateError` gives `isError: true` with its message.

- [ ] **Step 1: Write failing tests** that drive `Server::handle`:

```rust
#[test] fn initialize_echoes_known_version()
#[test] fn initialize_unknown_version_gets_latest()
#[test] fn notification_gets_no_reply()             // {"jsonrpc":"2.0","method":"notifications/initialized"}
#[test] fn tools_list_has_two_tools()
#[test] fn request_context_text_has_no_store_data() // text matches ^pending r_[0-9a-f]{16}\n and holds no fixture title or turn text
#[test] fn get_approved_pending_then_text()         // approve through Gate between calls; second text == preview.text
#[test] fn bad_json_is_parse_error()                // -32700, id null
#[test] fn oversized_line_is_refused()              // 1 MiB + 1 byte line → -32600
#[test] fn unknown_tool_is_invalid_params()
#[test] fn too_many_pending_is_tool_error()         // sixth request_context → isError true
```

Also `serve_round_trip` writes three lines into a `Cursor`, runs `serve`, and checks that each output line is valid JSON and that the ids match.
- [ ] **Step 2: Run** `cargo test -p carryover-mcp`. Expected: FAIL.
- [ ] **Step 3: Implement.** `carryover mcp` opens `Store::open(&Store::home())` and a `Gate` with `Redactor::builtin()`, then calls `serve(stdin.lock(), stdout.lock(), &gate)`. Errors go to `logs/` (kind only). Flush after each reply.
- [ ] **Step 4: Run** the full verify command. Expected: PASS.
- [ ] **Step 5: Commit** `feat(mcp): stdio MCP server with request_context and get_approved`

---

### Task 6: Local UI, part 1 (server, security, sessions)

**Files:**
- Create: `crates/ui/Cargo.toml`, `crates/ui/src/lib.rs`, `crates/ui/src/guard.rs`, `crates/ui/src/html.rs`, `crates/ui/src/sessions.rs`, `crates/ui/assets/style.css`
- Modify: `Cargo.toml`, `crates/cli/src/main.rs` (subcommand `ui`)
- Test: `crates/ui/tests/guard.rs`, `crates/ui/tests/sessions.rs`

**Interfaces:**
- Produces in `carryover_ui`:
  - `struct AppState { home: PathBuf, port: u16, token: String, csrf: String }` (Task 7 adds `clipboard: Arc<dyn Clipboard>`). `token` and `csrf` are `random_hex(32)`. Every handler opens `Store::open(&state.home)` inside `tokio::task::spawn_blocking`.
  - `pub fn router(state: AppState) -> axum::Router`.
  - `pub fn bind_addr(port: u16) -> SocketAddr`: always `127.0.0.1:<port>`.
  - `pub async fn run(home: PathBuf, port: u16, open_browser: bool, path: &str) -> anyhow::Result<()>`.
  - `html::esc(s: &str) -> String`: escapes `& < > " '`. Every value from the store goes through it.
- Guard (`guard.rs`, one axum middleware for all routes, in this order):
  1. **Host.** `Host` must be `127.0.0.1:<port>` or `localhost:<port>`, else 403. This blocks DNS rebinding.
  2. **Auth.**
     - A GET with `?t=<token>` sets the cookie `carryover_auth=<token>; HttpOnly; SameSite=Strict; Path=/` and answers 303 to the same path without `t`.
     - Every other request must carry that cookie, compared in constant time, else 403.
  3. **POST.**
     - `Origin`, if present, must be `http://127.0.0.1:<port>` or `http://localhost:<port>`.
     - `Sec-Fetch-Site`, if present, must be `same-origin`.
     - Each POST form has a `csrf` field that the handler checks with `guard::check_csrf(&state, &form.csrf)` before any change.
  4. **Headers on every response:**
     - `Content-Security-Policy: default-src 'none'; style-src 'self'; form-action 'self'; frame-ancestors 'none'`
     - `X-Frame-Options: DENY`, `Referrer-Policy: no-referrer`, `Cache-Control: no-store`, `X-Content-Type-Options: nosniff`
- Routes in this task:
  - `GET /`: 303 to `/requests` if any request is pending, else to `/sessions`.
  - `GET /sessions?q=`:
    - Without `q`: newest first, showing title, ended date, folder, turns, status, a private badge, and the ID.
    - With `q`: hits grouped by session, one block per session, at most 3 snippets each.
  - `GET /sessions/{id}`: the main thread, with `?all=1` adding sidechain turns. Parse the ID with `SessionId::parse` (else 404). Shows a private toggle form.
  - `POST /sessions/{id}/private` (`csrf`, `private=1|0`): 303 back.
  - `GET /static/style.css`: served with `include_str!`.
  - `/requests` is a placeholder page until Task 7.
- `carryover ui [--port <n>] [--no-open]`:
  - The default port is 0 (random). The server writes `ui.json` (`{"port":…, "pid":…, "token":…}`, mode 0600) in the store root and prints `Carryover UI: http://127.0.0.1:<port>/?t=<token>`.
  - It opens that URL with `open` unless `--no-open`. It removes `ui.json` on Ctrl-C.
  - If `ui.json` exists and a TCP connect to its port works, it opens that URL instead of starting a second server.

- [ ] **Step 1: Write failing tests.** Use `tower::ServiceExt::oneshot` on `router(state)` with a fixed token and csrf:

```rust
#[test] fn bind_addr_is_loopback()                  // bind_addr(0).ip().is_loopback() && it is 127.0.0.1
#[tokio::test] async fn wrong_host_is_403()          // Host: evil.com:<port>
#[tokio::test] async fn no_cookie_is_403()
#[tokio::test] async fn token_sets_cookie_and_redirects() // 303, Set-Cookie has HttpOnly and SameSite=Strict, Location has no "t="
#[tokio::test] async fn wrong_cookie_is_403()
#[tokio::test] async fn post_without_csrf_is_403()  // POST /sessions/<id>/private without csrf; private flag unchanged
#[tokio::test] async fn post_cross_origin_is_403()  // valid csrf but Origin: http://evil.com
#[tokio::test] async fn security_headers_present()  // CSP exactly as above on a 200 page
#[tokio::test] async fn session_text_is_escaped()   // a turn with `<script>alert(1)</script>` and `"><img src=x onerror=alert(1)>`: body has &lt;script&gt; and no raw "<script>alert" or "<img src=x"
#[tokio::test] async fn search_groups_by_session()  // 5 hits in one session give one block for it
#[tokio::test] async fn private_toggle_round_trip()
#[tokio::test] async fn bad_session_id_is_404()     // /sessions/cc:..%2Fx
```

- [ ] **Step 2: Run** `cargo test -p carryover-ui`. Expected: FAIL.
- [ ] **Step 3: Implement.** Hand-written HTML in `html.rs` (a layout function and small helpers), no template engine. Add `axum` and `tokio` to the `ui` crate only.
- [ ] **Step 4: Run** the full verify command, then `cargo tree -i hyper` and check that `hyper` is only under `axum`. Expected: PASS.
- [ ] **Step 5: Commit** `feat(ui): local UI server with host, token, csrf guards and session pages`

---

### Task 7: Local UI, part 2 (approvals, export, audit, facts)

**Files:**
- Create: `crates/ui/src/requests.rs`, `crates/ui/src/export.rs`, `crates/ui/src/clipboard.rs`, `crates/ui/src/audit.rs`
- Modify: `crates/ui/src/lib.rs`, `crates/cli/src/main.rs` (subcommand `pack`)
- Test: `crates/ui/tests/requests.rs`, `crates/ui/tests/export.rs`

**Interfaces:**
- Consumes: `Gate` (Task 4), guard and `AppState` (Task 6).
- Produces:
  - `trait Clipboard: Send + Sync { fn set(&self, text: &str) -> io::Result<()>; fn get(&self) -> io::Result<String>; }`, with `Pbcopy` (runs `pbcopy` / `pbpaste`) and `FakeClipboard` behind `#[cfg(any(test, feature = "test-util"))]`.
  - `clear_later(clip: Arc<dyn Clipboard>, hash: String, after: Duration)`: after `after`, it empties the clipboard only if its sha256 still equals `hash`. The UI uses 120 s.
- Session lists in forms: one text field `sessions` with IDs split by spaces. The gate enforces the limit of 3.
- Routes:
  - `GET /requests`: pending requests first, then the last 20 decided.
    - Each pending request shows client, reason, query, age, and the suggested sessions with titles. The titles are local only.
    - A pending request links to its detail page.
  - `GET /requests/{id}`:
    - A form with `sessions` (filled with the suggestions), `sidechain` (checkbox) and `csrf`, which posts to `/requests/{id}/preview`.
    - A Block form.
    - A search box. Its results list session IDs to add.
  - `POST /requests/{id}/preview`:
    - Shows `gate.preview(..)` in a `<pre>` (escaped), with the redaction and omitted counts.
    - Below it, an Approve form with hidden `sessions`, `sidechain`, `seen_hash` and `csrf`.
  - `POST /requests/{id}/approve`:
    - Success: 303 to `/requests` with a notice.
    - `Changed`: the page says `The sessions changed after the preview. Preview again.`
    - `NotPending`: the page says `This request is no longer pending.`
  - `POST /requests/{id}/block`
  - `GET /export?sessions=…`: the same form as the request detail, posting to `/export/preview`.
  - `POST /export/preview`
  - `POST /export/copy`:
    - Runs `gate.export_paste(..)`, then `clipboard.set(text)`, then `clear_later(.., 120 s)`.
    - The page says `Copied. The clipboard is cleared in 2 minutes.`
  - `GET /audit`: the last 200 audit events (time, request, event, detail).
  - `GET /facts`: active facts with their source links. With none, it shows `No facts yet. Facts come from local Ollama in a later version.`
- `carryover pack <id>...`: runs `ui::run(.., path = "/export?sessions=<ids>")`. It needs 1-3 IDs, each checked with `SessionId::parse`.

- [ ] **Step 1: Write failing tests:**

```rust
#[tokio::test] async fn preview_then_approve_stores_exact_text() // approve; store.request_content(id) == preview body text (unescaped)
#[tokio::test] async fn approve_refuses_changed_preview()        // preview, then upsert the session with a new turn, then approve with the old seen_hash → "Preview again", still pending
#[tokio::test] async fn approve_four_sessions_is_refused()        // message shown, still pending
#[tokio::test] async fn approve_expired_shows_not_pending()     // request inserted with created = now - 11 min
#[tokio::test] async fn block_sets_blocked()
#[tokio::test] async fn copy_uses_clipboard_and_audits_paste()   // FakeClipboard holds the text; audit has `paste`
#[test] fn clear_later_clears_only_unchanged()                   // 50 ms delay: unchanged → ""; changed by the user → kept
#[tokio::test] async fn audit_page_lists_events()
#[tokio::test] async fn facts_empty_state()
#[tokio::test] async fn every_post_route_needs_csrf()            // loop over all 6 POST routes of Tasks 6-7: no csrf → 403
```

- [ ] **Step 2: Run** `cargo test -p carryover-ui`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the full verify command. Expected: PASS.
- [ ] **Step 5: Commit** `feat(ui): approval queue, preview, paste pack, audit and facts pages`

---

### Task 8: End-to-end test, deny rules, threat model, README

**Files:**
- Create: `crates/cli/tests/mcp_e2e.rs`, `docs/threat-model.md`
- Modify: `deny.toml`, `README.md`, `docs/superpowers/plans/plan-1-followups.md`

- [ ] **Step 1: Write the end-to-end test** `mcp_e2e.rs`. Spec §9: "MCP end to end over stdio (request, approve through the UI API, get the approved content)".
  1. Pull the synthetic fixtures into a tempdir home (`CARRYOVER_CLAUDE_ROOT` = the Plan 1 fixture folder copy).
  2. Spawn `carryover mcp` with `CARRYOVER_HOME` set. Send `initialize`, `notifications/initialized` and `tools/call request_context`. Read the request ID.
  3. In-process: build `router(AppState { home, .. })`. POST `/requests/<id>/preview`, then `/approve`, with cookie and csrf.
  4. Call `get_approved` over stdio. Assert:
     - the text is equal to the approved preview, byte for byte;
     - its sha256 is the `sent` audit hash;
     - no session ID other than the approved ones appears in any byte written to the MCP stdout during the run;
     - the process exits 0 when stdin closes.
- [ ] **Step 2: Run** `cargo test -p carryover-cli --test mcp_e2e`. Expected: PASS. Earlier tasks built every part, so this test should pass at once. If it fails, fix the part that is wrong and say which part in the report.
- [ ] **Step 3: deny.toml.** Change the `hyper` ban to `{ crate = "hyper", wrappers = [<the crates that `cargo tree -i hyper` shows depend on it, axum side only>] }`. Keep every other ban.
- [ ] **Step 4: `docs/threat-model.md`**, short sections:
  - **What we protect:** session text, facts, secrets inside sessions.
  - **From whom:**
    - web pages in the browser (CSRF, DNS rebinding, clickjacking);
    - other local processes and users;
    - an MCP client or a prompt-injected model that asks for more than it should;
    - the provider that gets an export;
    - hostile text inside a transcript (HTML or script in the UI);
    - supply chain.
  - **How:** map each threat to its control in this plan (guard steps, CSP, escaping, 3-session limit, expiry, the preview equals the sent text, fail closed, audit, stdio only, deny bans, `0700` store).
  - **Out of scope:** root or malware on the Mac; FileVault off (Plan 4 warns); what a provider keeps after an export; copying text by hand from the preview page (not audited).
- [ ] **Step 5: README.** Add `ui`, `pack` and `mcp` usage. Add MCP setup:
  - Claude Code: `claude mcp add carryover -- carryover mcp`.
  - Gemini CLI: `{"mcpServers": {"carryover": {"command": "carryover", "args": ["mcp"]}}}` in `~/.gemini/settings.json`.
  - Say that `carryover ui` must run to approve requests.
- [ ] **Step 6: Follow-ups file.** Remove the items this plan fixed from `plan-1-followups.md`. Keep the others.
- [ ] **Step 7: Run** the full verify command. Expected: PASS.
- [ ] **Step 8: Commit** `test: MCP end to end; docs: threat model, README; deny: allow hyper only under axum`
