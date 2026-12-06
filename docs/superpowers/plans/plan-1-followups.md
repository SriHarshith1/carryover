# Plan 1 follow-ups (parked by the final review)

Items that later plans must handle. Source: final whole-branch review of Plan 1.

## Before Plan 2 export (gate, MCP, pack)
- Phone regex misses formats such as "+91 98765 43210". Export redaction (KindSet::All) needs it.
- Private key pattern needs the END line. A cut key is stored in clear. Accept a key with no END line.
- `upsert_session` replaces user fields. Keep `private` (and similar fields) across upserts.
- Re-clean on cleaner change: store a clean version and re-clean when it differs, or add `pull --force`.
- Validate session ids in the store (`^[a-z]+:[A-Za-z0-9-]{1,64}$`) before MCP and UI take ids.
- `clean` hard-codes `app: "claude-code"`, and main.rs hard-codes `cc:`. Pass the adapter's app.
- `pull` logs to `Store::home()`, not to the opened store root. Add `Store::root()`.
- `rewrite_index` runs after every upsert (O(N^2) on the first pull). Add a batch API.

## Plan 4 (hardening)
- chmod 000 tests fail as root (the no-network job with `unshare -r` gives uid 0).
- Session file is written before the DB transaction. A failed tx self-heals on the next pull.
- Manifest is created in `open()` without the lock (first-open race).
- Dangling symlink settings path gets replaced by a regular file.
- `ensure_private_dir` sets 0700 on any existing `CARRYOVER_HOME`. Refuse a non-empty folder with no manifest.
- Hook budget is checked once after read and clean. A very large transcript can overrun during read.
- A panic in the hook is silenced, but no test covers it. `shell_quote` has no test with an apostrophe in the path.
- The schema test uses a substring check. Assert `definitions[name].is_object()`.
- The real-data test asserts 0 partial sessions. Add a comment that points at the 5 % Partial threshold.
- cargo-deny was not run locally. Check the first CI run.
