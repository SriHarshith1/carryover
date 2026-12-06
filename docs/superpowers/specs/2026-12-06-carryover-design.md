# Carryover: design spec (v1)

Date: 2026-12-06
Status: draft for review
Working name: `carryover` (can change before the first release)
Architecture board: https://claude.ai/artifact/J8uhepq8J5qY7AEBnYxksc

## 1. Goal

Move your sessions and memory from one LLM app to another, and keep the link
from every answer to the session it came from. Memory stays on your Mac. Only
sessions that you approve leave it.

- **Who it is for:** an open-source CLI and MCP server. The author is the first user.
- **v1 source:** Claude Code only (`~/.claude/projects/**/*.jsonl`).
- **Later sources:** ChatGPT export, Claude.ai export, Gemini Takeout. Each one is a new adapter.
- **Success:** you ask a different model (for example Gemini CLI) "what did I decide about X?". It answers correctly and cites the correct session, and nothing left the Mac except the sessions that you approved.

### Non-goals (v1)

- No cloud sync, no accounts, no sharing between users.
- No training or fine-tuning dataset export.
- No API-based fact extraction.
- No renderers to vendor API message formats (later).
- No export in a vendor import format, for example the ChatGPT export format for Gemini's importer (later, after a terms check).

## 2. Core rules

1. **Only approved sessions leave.** An approved export carries up to 3 sessions and the facts that come from those sessions. Nothing else leaves the Mac: no titles before approval, no search results, no other facts, no logs, no telemetry.
2. **At most 3 chats per export.** The gate enforces this on the server side.
3. **Every export needs your approval** in the local UI. MCP requests wait for it.
4. **No network out.** The only network use is localhost: the UI and Ollama.
5. **Fail closed.** If redaction or any gate step fails, nothing is sent.
6. **Stay inside provider terms.** Use exported data as context only. Never use it to train models. The README states this.

## 3. Stack

- **Rust** for everything that ships: one binary, `carryover`.
- **Python** (`uv`) for the eval suite only. It does not ship.

## 4. Components (Cargo workspace)

| Crate | Job |
|---|---|
| `format` | Types for `Manifest`, `Session`, `Turn`, `Fact`, `SourceRef`. Has a format version. Exports a JSON Schema. |
| `adapters` | `SourceAdapter` trait: find sessions, read one session. v1: `claude_code`. |
| `clean` | Removes noise records, strips thinking blocks, changes tool calls to short text, redacts secrets and personal data. |
| `store` | Safe JSONL writes and the SQLite index (sessions, FTS5 turn search, facts, approvals). Skips unchanged sessions. |
| `facts` | Extracts facts through an `LlmClient` trait. v1 has one client: local Ollama. Each fact has a `SourceRef`. |
| `gate` | Approval queue, 3-chat limit, local search for suggestions, redacted preview. |
| `carryover` (bin) | Subcommands: `pull`, `search`, `show`, `facts`, `pack`, `ui`, `mcp`, `hook install`. |

### MCP server

stdio only (`rmcp`). Two tools:

- `request_context(query, reason)`: the gate searches locally and queues a request with up to 3 suggested sessions. It returns `pending <request_id>` at once.
- `get_approved(request_id)`: returns the approved, redacted content, or `pending`, `blocked` or `expired`. The content starts with the facts from the approved sessions, then the main-thread turns. Each item carries its `SourceRef`.

The model never blocks while it waits, so client timeouts do not break a request.

### Local UI

`axum` with htmx. htmx and CSS are built into the binary. No CDN.

- Listens on `127.0.0.1` only, with a random token in the URL, a `Host` header check and a CSRF token on each form.
- Pages: session list and search, session view, approval queue, export (up to 3 chats as a paste pack), facts, audit log.

## 5. Data flow

### Into the store

1. A Claude Code session stops. The Stop hook gets `session_id` and `transcript_path` and runs `carryover pull --session <id>`.
2. The adapter reads the JSONL. The cleaner makes turns.
3. The store writes `sessions/<id>.jsonl` and updates the index. Same source hash: no work. A continued session gets written again.
4. The session gets the mark `facts_pending`. The hook does not wait for an LLM.
5. `carryover pull --all` does the first full import.

### Facts

- `carryover facts` or a UI button runs pending sessions through local Ollama.
- Optional `facts.auto = true` runs it in the background after each pull.
- A new fact can supersede an old one (`supersedes`). The old fact becomes `superseded`.

### Out of the store

- **MCP:** `request_context` → gate → you approve, change or block in the UI → `get_approved`.
- **Paste pack:** pick up to 3 chats in the UI, preview, copy. The clipboard is cleared after 2 minutes.
- Each export is written to the audit log.

## 6. Open format

Store location: `~/.carryover/` (not in an iCloud-synced folder). Permissions `0700`. Contains `.metadata_never_index`.

```text
~/.carryover/
  manifest.json
  sessions.jsonl          # session index
  sessions/<id>.jsonl     # full turns
  facts.jsonl
  index.sqlite            # FTS5 search, approvals, audit log
  logs/                   # IDs, counts and errors only, never session text
```

```jsonc
// manifest.json
{"format_version": 1, "created": "2026-12-06T12:00:00Z",
 "sources": [{"app": "claude-code", "path": "~/.claude/projects", "last_pull": "..."}]}

// sessions.jsonl
{"id": "cc:c9c635f8-...", "app": "claude-code", "title": "circuit board agent",
 "started": "...", "ended": "...", "folder": "~/Desktop/workspace/Projects - Scrap",
 "git_branch": null, "models": ["claude-opus-5-5"], "turns": 84,
 "private": false, "status": "ok", "source_hash": "sha256:..."}

// sessions/<id>.jsonl
{"session": "cc:c9c635f8-...", "id": "a41e...", "parent": "9b02...",
 "role": "assistant", "model": "claude-opus-5-5", "ts": "...",
 "text": "...", "sidechain": false}

// facts.jsonl
{"id": "f_012", "text": "Prefers replies in Simplified Technical English",
 "kind": "preference", "status": "active", "supersedes": null,
 "source": {"session": "cc:c9c635f8-...", "turn": "a41e..."}, "created": "..."}

// approvals (SQLite), also the audit log
{"id": "r_12", "client": "gemini-cli", "reason": "...", "query": "...",
 "sessions": ["cc:c9c635f8-..."], "status": "approved",
 "created": "...", "decided": "...", "sent_hash": "sha256:..."}
```

### Format rules

- **IDs have an app prefix:** `cc:` (Claude Code). Later `gpt:`, `cai:`, `gem:`.
- **Roles:** `user`, `assistant`, `tool_summary` (one short line per tool call).
- **Branches are kept.** Each turn keeps its `parent`. The main thread is the path to the last leaf (from Claude Code's `last-prompt` record, `leafUuid`).
- **Subagent turns are kept** with `sidechain: true`. Packs and MCP content leave them out unless you include them.
- **Session `status`:** `ok`, `partial` (more than 5% of lines failed) or `source_missing` (Claude Code deleted the source).

### What the Claude Code adapter keeps

From the real files: `sessionId`, `uuid`, `parentUuid`, `timestamp`, `cwd`, `gitBranch`, `isSidechain`, `message.model`, `message.content` (text parts), `ai-title` and `custom-title`, `last-prompt.leafUuid`.

It drops: `attachment`, `file-history-snapshot`, `cost-state`, `mode`, `permission-mode`, hook output in `system` records, thinking blocks and their signatures.

## 7. Error handling

- **Hook:** always exits 0, 2-second limit, errors go to `logs/`. A file lock serialises parallel pulls. SQLite in WAL mode.
- **Bad input:** unknown record types are skipped and counted. Broken lines are skipped and reported. More than 5% failed: `partial`.
- **Writes:** temporary file, then rename.
- **Ollama down:** facts stay `pending`. The UI shows it.
- **Bad LLM output:** checked against the fact schema. One retry, then skip and log.
- **Gate:** more than 3 IDs is rejected. Requests expire after 10 minutes. A redaction error blocks the export. Private sessions never show as suggestions.

## 8. Security

- **Network:** the only network code is the Ollama client, and it refuses every address except `127.0.0.1` and `::1`. The UI binds `127.0.0.1`. MCP is stdio. No telemetry, no update checks, no crash reports.
- **Code:** `#![forbid(unsafe_code)]` in every crate. Few dependencies. `cargo-deny` and `cargo-audit` in CI. `Cargo.lock` committed.
- **Untrusted input:** fuzz tests on the adapter and the cleaner.
- **Redaction:** built-in patterns (`sk-`, `ghp_`, `AKIA`, JWTs, private keys, emails, phone numbers) plus user rules. The preview marks each redaction.
- **Disk:** warn at first run if FileVault is off.
- **Threat model:** `docs/threat-model.md` lists what we protect, from whom, and how.
- No software is free of all vulnerabilities. These steps keep the attack surface small, and tests check each rule.

## 9. Testing

No real session content in the repo. Committed test data is synthetic.

- **Unit tests (test-first)** for each crate: round trips, fixtures with branches and broken lines, redaction must and must-not tables, idempotent pulls, parallel pulls, crash during write, gate limits and expiry, UI token, `Host` and CSRF checks.
- **Integration:** MCP end to end over stdio (request, approve through the UI API, get the approved content). Stop hook with a fake event, exit 0 within 2 seconds, also with a broken store.
- **Leak tests:** the full suite runs in a Linux network namespace with no network. Each MCP test compares what left with what was approved. Any extra byte fails.
- **Fuzz:** short run in each CI build, longer run each night.
- **Local only:** `cargo test -- --ignored` reads the real `~/.claude/projects/` (under 5% failed lines, every session has a title and a main thread).
- **Evals (Python):** a public synthetic set runs against Gemini CLI, Codex and Claude. A personal set (never committed) runs only against local Ollama models. Metrics: correct answer, correct cited session, zero leaks. The auto-approve mode exists only in builds with the `eval-mode` feature.
- **CI:** `cargo fmt --check`, `clippy -D warnings`, tests, `cargo-deny`, `cargo-audit`, no-network job, fuzz smoke run.
- **Manual check before v1:** install the hook, end a real session, see it in the UI, approve a request from Gemini CLI, check the audit log.

## 10. Open questions

- **Project name:** working name `carryover`.
- **Provider terms:** check the OpenAI and Google terms again before their adapters.
