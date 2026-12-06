# Plan 1 follow-ups (parked by the final review)

Items that later plans must handle. Source: final whole-branch review of Plan 1.

## Still open from the Plan 2 list
Plan 2 fixed the other items in this list (phone and private key redaction, `private` kept across upserts, `clean_version` re-clean, session id checks, adapter app, `Store::root()`).
- `rewrite_index` runs after every upsert (O(N^2) on the first pull). Add a batch API.

## Plan 4 (hardening)
- UI cookie is sent to every 127.0.0.1 port (final review of Plan 2, I1). Serve the UI on a per-run `<random>.localhost` host and accept only that Host. Check Safari first.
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
