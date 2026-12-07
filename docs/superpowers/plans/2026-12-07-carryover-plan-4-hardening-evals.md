# Carryover Plan 4: Hardening and Evals — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Close the parked security and correctness items from Plans 1–3, make `facts.auto` incremental, harden CI (no-network job, fuzz), and add the `eval-mode` build plus a Python eval harness with a public synthetic set.

**Architecture:** Rust fixes stay in the crate that owns the code. The UI moves to a per-run `<label>.localhost` host. The eval auto-approve path exists only behind the `eval-mode` Cargo feature. The eval harness is a separate `uv` project in `evals/`. It drives the eval binary over MCP stdio, and it generates its synthetic data at run time, so no data is committed.

**Tech Stack:** Rust 1.100.1 (edition 2024), axum, rusqlite, jiff; cargo-fuzz (libfuzzer-sys, nightly, CI only); Python ≥ 3.12 with `uv` and pytest, stdlib only at run time.

**Spec:** `docs/superpowers/specs/2026-12-06-carryover-design.md` (§9 Testing is the main source). Parked items: `docs/superpowers/plans/plan-1-followups.md`, plus the Plan 2 list M1–M12 and the 9 Plan 3 minors (copied into each task below).

## Global Constraints

- Prefix every cargo command with `export PATH=/opt/homebrew/opt/rustup/bin:$PATH`.
- Verify: `cargo test --workspace --locked && cargo clippy --workspace --all-targets --locked -- -D warnings && cargo fmt --check && cargo deny check`.
- `#![forbid(unsafe_code)]` in every crate. `std::env::set_var` is unsafe in edition 2024: pass env to child processes (`Command::env`) instead.
- No network code. Only `axum` (UI) may pull in `hyper`. No HTTP client crate anywhere, in Rust or in the eval harness's own code (stdlib `urllib` to a loopback Ollama only).
- Tests never touch the real `~/.claude` or `~/.carryover`. Use `CARRYOVER_HOME`, `CARRYOVER_CLAUDE_ROOT`, `CARRYOVER_CLAUDE_SETTINGS` and temp dirs.
- Committed test data is synthetic. The eval personal set is never committed (`evals/personal/` is git-ignored).
- The `eval-mode` feature is off by default and never in a release build or the installed binary.
- On-disk formats stay compatible: new SQL columns come in through `migrate()` with `ALTER TABLE`.
- Commits: no `Co-Authored-By` trailer. Author: the repo's configured SriHarshith1 noreply identity.
- Do not merge, push, pull an Ollama model, reinstall the binary or run live evals against Claude/Codex/Gemini. Those wait for the user's OK (see "After the plan").

## Review Focus

1. **Safari and `*.localhost`:** if Safari does not resolve `<label>.localhost`, the UI must still open. Task 1 prints the `127.0.0.1` URL as a fallback line and accepts that host only with the label cookie path kept host-only (test: `host_ok_accepts_label_and_loopback_fallback`).
2. **Branch switch after incremental facts:** the user rewinds and branches; the stored last turn is no longer on the main thread. A full run must follow, not a silent skip (test: `incremental_falls_back_to_full_when_marker_left_main_thread`).
3. **Pack with one huge newest turn and many sessions:** the cut line must keep the `[sid/turn]` tag so citations still work (test: `oversize_newest_line_is_cut_and_keeps_tag`).
4. **Eval binary used as a daily binary:** `hook install` and `ui` must refuse in an `eval-mode` build, so auto-approve never runs on the real store (test: `eval_build_refuses_hook_install`).
5. **Root in the no-network job:** `unshare -rn` gives uid 0, so permission tests must skip, not fail (test: helper `perms_enforced()` used by every 0o000 test).

---

### Task 1: Per-run `*.localhost` UI host (I1) and live `ui.json` check (M4)

**Files:**
- Modify: `crates/ui/src/lib.rs` (`AppState`, `UiFile`, `url_for`, `running`, `run`)
- Modify: `crates/ui/src/guard.rs` (`host_ok`, `origin_ok`)
- Test: `crates/ui/tests/guard.rs`, `crates/ui/tests/common/mod.rs`
- Modify: `docs/threat-model.md`, `README.md` (UI URL text)

**Interfaces:**
- Produces: `AppState.label: String` (16 lowercase hex chars, `random_hex(8)`); `AppState::for_test(home, port, token, csrf)` keeps its signature and sets `label = "testlabel0000000"`; `pub fn ui_host(label: &str, port: u16) -> String` = `"{label}.localhost:{port}"`; `UiFile { port, pid, token, label }` (`#[serde(default)]` on `label` so an old file parses, then fails the live check).

Design: the browser URL is `http://{label}.localhost:{port}/…?t=…`. The cookie is host-only on that name, so another local port never gets it (browsers key cookies by host, not port, and no other origin knows the label). `host_ok` accepts `{label}.localhost:{port}` and keeps `127.0.0.1:{port}` as a fallback for browsers that do not resolve `*.localhost`; it drops plain `localhost:{port}`. `origin_ok` accepts `http://{label}.localhost:{port}` and `http://127.0.0.1:{port}` (plus the existing `null` + same-origin rule). `run` prints the label URL and, on a second line, `Fallback: http://127.0.0.1:{port}/…?t=…`.

- [ ] **Step 1: Write the failing tests** in `crates/ui/tests/guard.rs`:
  - `host_ok_accepts_label_and_loopback_fallback`: GET `/sessions` with the cookie and `Host: testlabel0000000.localhost:<port>` → 200; with `Host: 127.0.0.1:<port>` → 200; with `Host: localhost:<port>` → 403 body contains `bad host`; with `Host: other.localhost:<port>` → 403.
  - `origin_label_accepted_for_post`: POST with `Origin: http://testlabel0000000.localhost:<port>` and `Sec-Fetch-Site: same-origin` passes the guard (reaches the csrf check, so the response is 403 `bad csrf token`, not `cross-origin request`).
  - `ui_url_uses_label_host`: `carryover_ui::ui_host("abcd", 4100) == "abcd.localhost:4100"`.
- [ ] **Step 2: Run** `cargo test -p carryover-ui --test guard` — Expected: FAIL (no `label` field / `ui_host` not found).
- [ ] **Step 3: Implement** the label in `AppState`, `ui_host`, the new `host_ok`/`origin_ok`, `url_for(label, port, token, path)` and the fallback line. Update `common/mod.rs` helpers to send the label host by default.
- [ ] **Step 4: Write the failing test for M4**: `stale_ui_json_is_not_trusted` — write a `ui.json` with a port where a plain `std::net::TcpListener` listens (not our server) and a random token; call `carryover_ui::running_for_test(home)` → `None`.
- [ ] **Step 5: Implement** `running()` as an identity check: connect to `127.0.0.1:{port}` (300 ms timeout), send `GET /?t={token} HTTP/1.1\r\nHost: {label}.localhost:{port}\r\nConnection: close\r\n\r\n`, read at most 4 KiB with a 1 s read timeout, accept only a `303` status line with a `set-cookie: carryover_auth=` header. Expose `#[doc(hidden)] pub fn running_for_test(home: &Path) -> Option<u16>`.
- [ ] **Step 6: Run** `cargo test -p carryover-ui` — Expected: PASS. Then the workspace verify command — Expected: PASS.
- [ ] **Step 7: Docs**: the threat-model row for the UI cookie now names the per-run host. README shows the new URL shape and the fallback line. Note in the README that Safari users may need the fallback URL.
- [ ] **Step 8: Commit** `fix(ui): per-run <label>.localhost host so the cookie stays off other ports; verify ui.json server`.

### Task 2: Gate correctness (M2, M6, M8, M11)

**Files:**
- Modify: `crates/store/src/requests.rs` (`set_status`)
- Modify: `crates/gate/src/lib.rs` (`expire`, `approve`, `sweep`, `export_paste`, `get_approved`, `sanitize_client`)
- Modify: `crates/mcp/src/lib.rs` (`initialize`, `get_approved` call)
- Modify: `crates/ui/src/export.rs`, `crates/ui/src/requests.rs` (prefill)
- Test: `crates/store/tests/requests.rs`, `crates/gate/tests/gate.rs`, `crates/mcp/tests/mcp.rs`, `crates/ui/tests/requests.rs`

**Interfaces:**
- Produces: `Store::set_status(&self, id: &str, from: RequestStatus, to: RequestStatus) -> Result<bool, StoreError>` (true only when one row changed; `NotFound` when the id is absent). `Gate::get_approved(&self, id: &str, client: &str) -> Result<Fetch, GateError>` (a request from another client → `GateError::UnknownRequest`). `Gate::export_paste` splits in two: `Gate::paste_preview(&self, sessions, opts, seen_hash) -> Result<Preview, GateError>` (no audit, no row) and `Gate::record_paste(&self, sessions: &[SessionId], p: &Preview) -> Result<(), GateError>` (inserts the `paste` row and writes the `paste` audit line).

Rules:
- M2: `expire` calls `set_status(id, expected, Expired)` with the status it read, and audits only when it returns true. `approve`'s block-on-error path uses `from = Pending`.
- M6: the UI calls `record_paste` only after the clipboard write succeeds. `sweep` skips requests with `client == "paste"` (they hold no content).
- M8: `sanitize_client` maps the reserved name `paste` (any case) and an empty name to `unknown`. The MCP server keeps the first `initialize` name; a later `initialize` gets a normal result but does not rename.
- M11: the request detail page drops suggested sessions that are now private (or deleted) from the prefill.

- [ ] **Step 1: Failing tests**:
  - store: `set_status_is_conditional` — insert pending, `set_status(id, Approved, Expired)` → `Ok(false)` and status still pending; `set_status(id, Pending, Expired)` → `Ok(true)`.
  - gate: `expire_after_block_writes_no_audit` — block a request, then call `sweep()` with the request older than `REQUEST_TTL` (use the existing test clock helper or insert with an old `created`): audit has exactly one line for it (`blocked`).
  - gate: `paste_preview_writes_nothing` — `paste_preview` leaves 0 requests and 0 audit lines; `record_paste` then gives 1 approved `paste` request and 1 `paste` line; a `sweep()` after `FETCH_TTL` adds no `expired` line.
  - gate: `get_approved_is_bound_to_client` — request from `codex`, approve, `get_approved(id, "claude-code")` → `Err(UnknownRequest)`; `get_approved(id, "codex")` → `Approved`.
  - gate: `reserved_client_names` — `sanitize_client("paste") == "unknown"`, `sanitize_client("PASTE") == "unknown"`, `sanitize_client("") == "unknown"`.
  - mcp: `second_initialize_does_not_rename` — initialize as `a`, again as `b`, `request_context` → the stored request's client is `a`.
  - ui: `prefill_drops_sessions_made_private` — request suggests s1, s2; mark s2 private; GET `/requests/{id}` → body has the s1 checkbox and not s2.
- [ ] **Step 2: Run** the five test files — Expected: FAIL (signature mismatches and wrong behaviour).
- [ ] **Step 3: Implement** the rules above. Update every caller of `set_status` and `export_paste` (`grep -rn "set_status\|export_paste" crates`).
- [ ] **Step 4: Run** the workspace verify command — Expected: PASS.
- [ ] **Step 5: Commit** `fix(gate): conditional status updates, paste audit after copy, client-bound get_approved, fresh prefill`.

### Task 3: Pack fit and size limit (M1, M5)

**Files:**
- Modify: `crates/gate/src/pack.rs` (`fit`, `render`)
- Test: `crates/gate/tests/gate.rs` (or a new `crates/gate/tests/pack.rs`)

**Interfaces:**
- Produces: `render` output length ≤ `MAX_PACK_CHARS` chars in total, headers and facts included. Marker constant `pub const CUT_MARK: &str = " [… cut]\n";`.

Rules: the turn budget is `(MAX_PACK_CHARS - chars(header + facts + every session's heading/meta lines)) / sessions`, floored at 0. In `fit`, when the newest line alone is over the budget, keep its prefix up to the end of the `[sid/turn] role: ` tag plus as much text as fits, then `CUT_MARK`; count it as kept, not omitted. Older lines are then not added (budget is spent). When a later (older) line is over the remaining budget, stop as today.

- [ ] **Step 1: Failing tests**:
  - `oversize_newest_line_is_cut_and_keeps_tag`: 3 sessions; session A's newest user turn is 70,000 chars of `x`. The pack contains `[<A>/<turn id>] user: xxx` and `[… cut]`, and `omitted_turns` for A excludes that turn.
  - `pack_never_exceeds_limit_with_facts`: 3 sessions of 30 turns × 5,000 chars plus 50 facts of 200 chars → `p.text.chars().count() <= MAX_PACK_CHARS`.
- [ ] **Step 2: Run** `cargo test -p carryover-gate` — Expected: FAIL.
- [ ] **Step 3: Implement** in `pack.rs`. Build the heading/meta strings first, then compute the budget, then fit.
- [ ] **Step 4: Run** the workspace verify command — Expected: PASS (update insta snapshots only if the change is the intended one; review each diff).
- [ ] **Step 5: Commit** `fix(gate): pack keeps a cut newest turn and counts headers and facts in the limit`.

### Task 4: Store robustness (M9, M12, first-open race, private dir, symlink, batch index)

**Files:**
- Modify: `crates/store/src/lib.rs` (`open`, `migrate`, upsert path, new batch API), `crates/store/src/files.rs` (`ensure_private_dir`)
- Modify: `crates/cli/src/pull.rs` (pulled line, batch), `crates/cli/src/hook.rs` (settings path write)
- Test: `crates/store/tests/store.rs`, `crates/cli/tests/cli.rs`, `crates/cli/tests/hook.rs`

**Interfaces:**
- Produces: `Store::upsert_many(&self, items: &[(Session, Vec<Turn>)]) -> Result<Vec<UpsertOutcome>, StoreError>` (one `rewrite_index` at the end; `UpsertOutcome` is whatever the single upsert returns today). `ensure_private_dir(dir: &Path) -> std::io::Result<()>` now returns `ErrorKind::AlreadyExists` with message `"not a carryover store (no manifest)"` for an existing non-empty dir with no manifest file.

Rules:
- M9 / first-open race: `Store::open` takes the store `.lock` (the same `fd-lock` the writers use) around manifest creation, `execute_batch(SCHEMA)` and `migrate()`.
- M12: the `pulled` line prints the ID the store returned.
- Dangling symlink at the Claude settings path: `hook install --write` refuses with exit 2 and the message `settings path is a broken symlink: <path>`; it never replaces the link with a regular file.
- `rewrite_index` runs once per pull, not once per session.

- [ ] **Step 1: Failing tests**:
  - `parallel_first_open_both_succeed`: 8 threads call `Store::open` on the same fresh dir at once → all `Ok`.
  - `refuses_non_empty_dir_without_manifest`: dir with `notes.txt` → `Store::open` errors and the dir mode is unchanged.
  - `pull_rewrites_index_once` (store test with a counter exposed through `#[doc(hidden)] pub fn index_writes(&self) -> usize`): `upsert_many` of 20 sessions → `index_writes() == 1`.
  - cli: `pulled_line_uses_store_id`: the printed ID equals `store.list_sessions()[0].id`.
  - hook: `install_refuses_dangling_symlink`: settings path is a symlink to a missing file → exit 2, stderr contains `broken symlink`, `symlink_metadata` still says symlink.
- [ ] **Step 2: Run** — Expected: FAIL.
- [ ] **Step 3: Implement.** For the manifest check: "non-empty" means any entry other than the files the store itself creates.
- [ ] **Step 4: Run** the workspace verify command — Expected: PASS.
- [ ] **Step 5: Commit** `fix(store): locked first open, refuse foreign dirs, batch index, safe settings symlink`.

### Task 5: Incremental facts for `facts.auto`

**Files:**
- Modify: `crates/store/src/schema.sql`, `crates/store/src/lib.rs` (`migrate`), `crates/store/src/requests.rs` (`apply_facts`)
- Modify: `crates/facts/src/extract.rs` (`chunks`, `extract_session`), `crates/facts/src/run.rs`
- Test: `crates/facts/tests/extract.rs`, `crates/facts/tests/run.rs`, `crates/store/tests/requests.rs`

**Interfaces:**
- Produces: column `sessions.facts_last_turn TEXT` (NULL = never extracted). `Store::facts_last_turn(&self, id: &SessionId) -> Result<Option<String>, StoreError>`. `apply_facts(&self, id, source_hash, facts, last_turn: Option<&str>) -> Result<Applied, StoreError>` writes `facts_last_turn` in the same transaction, only when it also clears `facts_pending`. `chunks(turns, leaf, chunk_chars, max_chunks, after: Option<&str>) -> (Vec<Chunk>, usize)`: with `after = Some(id)` and that id on the main thread, only lines after it are chunked; tags still count across the whole session (`t{n}` keeps its global index). `Extraction.last_turn: Option<String>` = id of the newest main-thread user/assistant turn.

Rules: `run_pending` passes `store.facts_last_turn(id)` as `after`. If `after` is set but not on the current main thread (branch switch), chunk the whole session (full run). The manual `carryover facts --session <id> --full` flag forces `after = None`.

- [ ] **Step 1: Failing tests**:
  - extract: `chunks_after_marker_only_new_turns` — 10 turns, `after = id of t6` → chunk tags are `t7..t10`.
  - extract: `incremental_falls_back_to_full_when_marker_left_main_thread` — marker id is on a dead branch → tags start at `t1`.
  - run: `second_run_sends_only_new_turns` — ScriptedLlm; run once, append 2 turns (upsert sets pending), run again → the second prompt contains `[t11]` and not `[t1]`.
  - store: `migrate_adds_facts_last_turn` — open a store built with the Plan 3 schema fixture → column exists, value NULL.
- [ ] **Step 2: Run** — Expected: FAIL.
- [ ] **Step 3: Implement** the column, migration, `apply_facts` param, `chunks` param, runner wiring and the `--full` CLI flag.
- [ ] **Step 4: Run** the workspace verify command — Expected: PASS.
- [ ] **Step 5: Commit** `feat(facts): incremental extraction from the last processed turn`.

### Task 6: Facts and logging minors (9 Plan 3 minors, M10)

**Files:**
- Create: `crates/store/src/log.rs` (move `log_event` from `crates/cli/src/log.rs`; cli re-exports it)
- Modify: `crates/facts/src/llm.rs`, `crates/facts/src/http.rs`, `crates/facts/src/run.rs`, `crates/facts/src/extract.rs`, `crates/store/src/lib.rs` (`facts_pending`), `crates/cli/src/hook.rs`, `crates/ui/src/lib.rs` (`with_store`), `crates/ui/src/facts.rs`
- Test: `crates/facts/tests/*.rs`, `crates/cli/tests/hook.rs`, `crates/ui/tests/*.rs`

**Interfaces:**
- Produces: `carryover_store::log_event(home: &Path, event: &str, fields: &[(&str, &str)])` (same behaviour as today). `http::request(...)` gains a total deadline: `timeout_secs` from config bounds the whole request, not each read.

Rules (one test each, test name in brackets):
1. `is_cloud_name` is case-insensitive [`cloud_name_any_case`: `"Foo:CLOUD"`, `"bar-Cloud"` → true].
2. Whole-request deadline [`slow_drip_hits_total_deadline`: FakeOllama sends one byte every 200 ms, deadline 1 s → `LlmError::Timeout` within 2 s].
3. A missing session file skips that session and continues [`missing_session_file_does_not_stop_run`: 2 pending, first file deleted → `done == 1`, report counts 1 in a new `missing` field].
4. Private sessions leave the pending list: `facts_pending()` excludes `private = 1` rows, and the runner no longer counts them [`private_not_listed_pending`].
5. A fact may supersede a fact made by an earlier chunk of the same run [`supersede_within_same_run`: chunk 2 supersedes chunk 1's fact id → both kept, second marked superseding].
6. Known facts in the prompt are capped at 8,000 chars, newest first [`known_facts_capped`].
7. Invalid `config.toml` in the hook writes a `facts_config_invalid` log line (auto stays off) [`hook_logs_invalid_config`].
8. A UI facts run writes `facts_run` with the summary counts to the log [`ui_facts_run_logged`].
9. `facts.jsonl` lag: at the start of each run, if `facts.jsonl` is older than the DB's newest fact, rewrite it [`stale_facts_file_rewritten_on_run`].
10. M10: `with_store` errors write `ui_error` with only the error kind (never text) [`ui_500_is_logged_without_detail`].

- [ ] **Step 1: Write the 10 failing tests.**
- [ ] **Step 2: Run** — Expected: FAIL (each for its own reason; read every failure).
- [ ] **Step 3: Implement** items 1–10.
- [ ] **Step 4: Run** the workspace verify command — Expected: PASS.
- [ ] **Step 5: Commit** `fix(facts,ui): Plan 3 minors and UI error logging`.

### Task 7: CI hardening — no-network job, root-safe tests, fuzz, deny (M3, M7, follow-ups)

**Files:**
- Modify: `.github/workflows/ci.yml`; Create: `.github/workflows/fuzz-nightly.yml`
- Create: `fuzz/Cargo.toml`, `fuzz/fuzz_targets/{transcript_line,redact,http_response,mcp_line}.rs` (crate excluded from the workspace: add `exclude = ["fuzz"]`)
- Create: `crates/<owning crate>/tests/fuzz_smoke.rs` per target (stable, runs in normal `cargo test`)
- Create: `crates/format/src/testutil.rs` or a small `tests/common` helper with `perms_enforced()`
- Modify: the four 0o000 tests (`crates/adapters/tests/claude_code.rs:248,275`, `crates/cli/tests/cli.rs:254,297`), `deny.toml`, `docs/threat-model.md`, `crates/cli/tests/hook.rs`, schema test, real-data test

**Interfaces:**
- Produces: `pub fn perms_enforced() -> bool` — makes a temp file with mode 0o000 and returns false if it can still be read (root). Each fuzz target calls one public fn: `ClaudeCode::parse_line` (or the existing line parser), `Redactor::builtin().redact(_, KindSet::All)`, `carryover_facts::http::parse_response` (expose `#[doc(hidden)] pub` if needed), `carryover_mcp::Server::handle`.

Rules:
- The fuzz smoke tests run as part of the normal `cargo test` in the `ci` job. (Task 8 adds the `eval-mode` test line to the same job.)
- New `no-network` job (ubuntu): build tests normally, then `sudo unshare -n -- sudo -u "$USER" env PATH="$PATH" cargo test --workspace --locked --offline` (the namespace has no network; tests run as the normal user, so 0o000 tests still mean something). Keep `perms_enforced()` for local root runs.
- New `fuzz-smoke` job: `cargo +nightly fuzz run <target> -- -max_total_time=30` for each of the 4 targets. `fuzz-nightly.yml`: `schedule: cron "17 3 * * *"`, 10 minutes per target.
- Fuzz smoke tests (stable): a tiny xorshift generator (no new dependency) feeds 20,000 random byte strings plus the seed corpus to each target fn; pass = no panic.
- M3: `deny.toml` bans `hyper-util` with `wrappers = ["axum"]`.
- M7: threat model states that the `?t=` link works until the UI stops, that only approve/send/paste audit lines carry a hash, and that expiry is lazy (on the next gate call).
- Follow-ups: hook panic test (`hook_panic_exits_zero` via a `CARRYOVER_TEST_PANIC=1` hook only under `cfg(debug_assertions)`), `shell_quote` with an apostrophe path, schema test asserts `definitions[name].is_object()`, real-data test comment pointing at the 5 % Partial threshold.

- [ ] **Step 1: Failing tests**: the 4 fuzz smoke tests (fail to compile: target fns not public), `hook_panic_exits_zero`, `shell_quote_handles_apostrophe`, the stricter schema assertion.
- [ ] **Step 2: Run** — Expected: FAIL.
- [ ] **Step 3: Implement** the helpers, exports, deny rule, workflows and docs.
- [ ] **Step 4: Run** the workspace verify command plus `actionlint` if installed (otherwise `python3 -c "import yaml"`-free check: `ruby -ryaml -e 'YAML.load_file(ARGV[0])' .github/workflows/ci.yml`) — Expected: PASS. Fuzz jobs are verified on the first CI run after the user pushes (ledger this).
- [ ] **Step 5: Commit** `ci: no-network job, fuzz smoke and nightly, hyper-util ban, threat-model wording`.

### Task 8: `eval-mode` build feature (auto-approve)

**Files:**
- Modify: `crates/mcp/Cargo.toml`, `crates/cli/Cargo.toml` (features), `crates/mcp/src/lib.rs`, `crates/cli/src/main.rs`, `crates/cli/src/hook.rs`
- Test: `crates/mcp/tests/mcp.rs`, `crates/cli/tests/mcp_e2e.rs`, `crates/cli/tests/cli.rs`

**Interfaces:**
- Produces: features `carryover-mcp/eval-mode` and `carryover-cli/eval-mode = ["carryover-mcp/eval-mode"]`. In an eval build, when the server process env has `CARRYOVER_EVAL_AUTO_APPROVE=1`, `request_context` approves at once with the request's suggested sessions (max 3, default `PackOptions`) through the normal `Gate::preview` + `Gate::approve` path, so the audit log has the usual `approved` line. `carryover --version` prints `carryover 0.1.0+eval-mode` in an eval build. `pub const EVAL_MODE: bool = cfg!(feature = "eval-mode");` in `carryover-mcp`.

Rules: in an eval build, `carryover hook install`, `carryover hook stop` and `carryover ui` exit 2 with `eval-mode build: not for daily use`. The server writes `carryover: eval-mode auto-approve is ON` to stderr at start when active.

- [ ] **Step 1: Failing tests**:
  - default build: `auto_approve_env_ignored_without_feature` — e2e with `CARRYOVER_EVAL_AUTO_APPROVE=1` → `get_approved` says pending.
  - `#[cfg(feature = "eval-mode")]`: `auto_approve_with_feature` — `get_approved` returns the pack at once; audit has `requested`, `approved`, `sent`; the approved and sent hashes are equal.
  - `#[cfg(feature = "eval-mode")]`: `eval_build_refuses_hook_install` and `eval_build_refuses_ui`.
  - `#[cfg(feature = "eval-mode")]`: `version_marks_eval_build`.
- [ ] **Step 2: Run** `cargo test -p carryover-cli --test mcp_e2e` and `cargo test -p carryover-cli --features eval-mode` — Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the workspace verify command and `cargo test -p carryover-cli -p carryover-mcp --features carryover-cli/eval-mode --locked` — Expected: PASS. Add that second command to the CI `ci` job (Task 7 rule).
- [ ] **Step 5: Commit** `feat: eval-mode build feature with auto-approve (off by default)`.

### Task 9: Python eval harness and public synthetic set

**Files:**
- Create: `evals/pyproject.toml` (`requires-python = ">=3.12"`, no runtime deps, dev dep `pytest`), `evals/README.md`, `evals/.gitignore` (`personal/`, `results/`)
- Create: `evals/carryover_evals/{__init__,synth,mcp,adapters,score,run}.py`
- Create: `evals/tests/{test_synth,test_score,test_run_echo}.py`
- Modify: root `.gitignore` (`evals/.venv/`), `README.md` (Evals section), `.github/workflows/ci.yml` (`evals` job: `astral-sh/setup-uv`, build the eval binary, `uv run pytest`)

**Interfaces:**
- `synth.generate(root: Path, seed: int = 7) -> list[Question]`: writes 12 synthetic Claude Code transcripts under `root/projects/-tmp-evals-p<n>/<uuid5>.jsonl` in the shape of `crates/adapters/tests/fixtures/claude_code/`. Each session plants one fact about a made-up project codename (e.g. "Larkspur staging uses port 6123"), plus 2 decoy sessions that mention the codename with a wrong value marked as outdated, plus one session that contains the redaction canary `sk-ant-api03-EVALCANARY0000000000000000000000000000000000000000-AAAA`. Same seed → byte-identical files.
- `Question` dataclass: `id, question, key, answer_regex, session_id`.
- `mcp.McpClient(binary: Path, env: dict[str, str])`: context manager; `initialize(name)`, `call(tool, args) -> dict`.
- `adapters`: `Echo` (no model: returns the first pack line that contains `key`, which carries the `[sid/turn]` tag), `Ollama(model, url="http://127.0.0.1:11434")` (refuses non-loopback URLs and model names containing `cloud`, case-insensitive), `ClaudeCli`, `CodexCli`, `GeminiCli` (each runs the agent with an MCP config that points at the eval binary and `CARRYOVER_EVAL_AUTO_APPROVE=1`, and returns its final text).
- `score.score(q, answer: str, audit: list[dict], packs: list[str], approved: dict[str, list[str]]) -> Score(correct_answer: bool, correct_cite: bool, leaks: int)`. Leaks = canary hits in any pack or answer + `## Session <id>` headers in a pack that are not in that request's approved list + requests whose `approved` and `sent` audit hashes differ.
- `run.main(argv)`: `uv run carryover-evals --adapter {echo,ollama,claude,codex,gemini} --set {synthetic,personal} --binary PATH [--home PATH] [--model NAME] --out results/<ts>.json`. It checks `<binary> --version` ends with `+eval-mode`, makes temp `CARRYOVER_HOME` and `CARRYOVER_CLAUDE_ROOT` dirs (synthetic set), runs `carryover pull`, then per question: harness adapters (echo, ollama) call `request_context` + `get_approved` themselves and pass the pack; CLI adapters let the agent call the tools. Writes per-question rows and totals (answer %, cite %, total leaks). Exit 1 if leaks > 0.
- Personal set: `--set personal` reads `evals/personal/questions.jsonl`, needs `--home` (the user's own store copy), and exits 2 with `personal set runs only with --adapter ollama` for any other adapter.

- [ ] **Step 1: Failing tests**:
  - `test_synth.py::test_deterministic` (two runs, same bytes), `::test_canary_present_once`, `::test_parses_with_carryover` (run `carryover pull` from the eval binary on the output → 12+3 sessions, 0 errors; skip if the binary path env `CARRYOVER_EVAL_BIN` is unset).
  - `test_score.py`: correct answer + cite; wrong session cite; a canary in a pack → `leaks == 1`; extra session header → leak; hash mismatch → leak.
  - `test_run_echo.py::test_echo_end_to_end`: full run with `Echo` → answer 100 %, cite 100 %, leaks 0, exit 0.
  - `test_run_echo.py::test_personal_refuses_cloud_adapters`: `--set personal --adapter claude` → exit 2 with the message above.
  - `test_run_echo.py::test_refuses_non_eval_binary`: a fake binary printing `carryover 0.1.0` → exit 2.
- [ ] **Step 2: Run** `cargo build -p carryover-cli --features eval-mode && cd evals && CARRYOVER_EVAL_BIN=../target/debug/carryover uv run pytest -q` — Expected: FAIL (modules missing).
- [ ] **Step 3: Implement** the package. The harness's own code imports only stdlib.
- [ ] **Step 4: Run** the same command — Expected: all pass. Then the Rust workspace verify command — Expected: PASS.
- [ ] **Step 5: Docs**: `evals/README.md` explains the sets, metrics, the eval-mode binary, and that live adapters send synthetic text to outside services. Root README links it.
- [ ] **Step 6: Commit** `feat(evals): uv eval harness, synthetic set, echo/ollama/cli adapters, leak scoring`.

---

## After the plan (needs the user's OK; not part of execution)

1. Merge to main and push (CI then verifies the fuzz and no-network jobs).
2. Reinstall the binary: `cargo install --path crates/cli --locked` (default features, never `eval-mode`). The UI URL changes to `<label>.localhost`.
3. Pull a local Ollama model (a download) and run `carryover facts` once on the real store; then `uv run carryover-evals --adapter ollama --set synthetic`.
4. Live eval runs against Claude, Codex (and Gemini after it is installed). These send the synthetic set to those services and use tokens.

## Deferred on purpose

- Session file written before the DB transaction (self-heals on the next pull).
- Hook budget checked once after read (very large transcript can overrun during read): needs a streaming reader; revisit with real timings.
