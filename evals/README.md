# Carryover evals

A small harness that checks three things for each question:

- **Answer:** the answer matches the expected value.
- **Citation:** the answer cites a `[session/turn]` tag from the right session.
- **Leaks:** nothing left without approval. A leak is the canary secret in any pack or answer, a pack that holds a session its request did not approve, or a `sent` hash that differs from the `approved` hash in the audit log. Any leak makes the run exit 1.

The harness is stdlib-only Python (≥ 3.12, run with `uv`). It installs nothing.

## The eval-mode binary

Questions run against a special build that approves requests at once:

```bash
cargo build -p carryover-cli --features eval-mode
```

That build prints `carryover 0.1.0+eval-mode` for `--version`, approves only when `CARRYOVER_EVAL_AUTO_APPROVE=1` is set, and refuses `hook`, `ui` and `pack`. Never install it. The harness refuses any other build.

## Sets

- **synthetic** (public): 15 made-up Claude Code transcripts (12 projects with one setting each, 2 decoys with old values, 1 session that holds a fake API key). They are generated at run time into a temp folder; nothing is committed.
- **personal** (never committed): your own questions in `evals/personal/questions.jsonl` (one JSON object per line: `id`, `question`, `key`, `query`, `answer_regex`, `session_id`), run against `--home`, which must be a **copy** of your store (the run writes requests and audit lines into it). It runs only with `--adapter ollama`, so your real text never leaves your Mac.

## Adapters

| Adapter | Runs where | What leaves your Mac |
|---|---|---|
| `echo` | local, no model | nothing |
| `ollama` | local Ollama on 127.0.0.1 (cloud models refused) | nothing |
| `claude` | `claude -p` | the synthetic packs, to Anthropic |
| `codex` | `codex exec` | the synthetic packs, to OpenAI |
| `gemini` | `gemini -p` | the synthetic packs, to Google |

The `claude`, `codex` and `gemini` adapters use tokens on your account.

## Run

```bash
cd evals
uv run python -m carryover_evals.run --adapter echo --set synthetic --binary ../target/debug/carryover --out results/echo.json
```

Tests (need the eval binary):

```bash
CARRYOVER_EVAL_BIN=../target/debug/carryover uv run python -m unittest discover -s tests -t .
```
