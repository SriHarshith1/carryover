# carryover

Carryover copies your Claude Code sessions into a local store. It cleans the text and keeps it searchable. You can use it to move your own history between assistants.

Carryover makes no network calls, except to a local Ollama on 127.0.0.1 when you run facts. Through Carryover, text leaves your Mac only when you approve it: at most 3 sessions, in the local UI, after you see the exact text. An assistant with file or shell access can still read `~/.carryover` itself. Block that folder in the assistant (see [docs/threat-model.md](docs/threat-model.md#limits)).

## Install

Needs Rust 1.89 or newer.

```
cargo install --path crates/cli
```

## Use

```
carryover pull --all                 # copy every Claude Code session
carryover pull --session <id>        # copy one session
carryover search <query> [--limit 20]
carryover show <id> [--all-branches] [--json]
carryover hook install               # print the Stop hook settings
carryover hook install --write       # merge the Stop hook into ~/.claude/settings.json
carryover ui [--port N] [--no-open]  # open the local UI (loopback only)
carryover pack <id>... [--no-open]   # open the UI export page for 1 to 3 sessions
carryover mcp                        # MCP server on stdio, for other assistants
```

`hook install --write` keeps your existing hooks. It saves a backup first as `settings.json.carryover-backup`. The Stop hook (`carryover hook stop`) pulls each session when it ends. It never prints and never fails a session.

## Local UI

`carryover ui` starts a web page on 127.0.0.1 and opens it in your browser at `http://<label>.localhost:<port>/`, where the label is random for each run. It also prints a `127.0.0.1` fallback URL for a browser that cannot open `*.localhost` (check this in Safari); the fallback is less private, see the threat model. Use it to browse and search sessions, mark sessions private, approve or block MCP requests, make a paste pack, and read the audit log.

`carryover pack <id>...` opens the export page with those sessions. Preview the pack, then copy it. The clipboard is cleared after 2 minutes.

## MCP

`carryover mcp` gives other assistants two tools: `request_context` and `get_approved`. A request does nothing until you approve it. Keep `carryover ui` running to see and approve requests.

Claude Code:

```
claude mcp add carryover -- carryover mcp
```

Gemini CLI, in `~/.gemini/settings.json`:

```json
{"mcpServers": {"carryover": {"command": "carryover", "args": ["mcp"]}}}
```

The flow: the assistant calls `request_context`, you pick at most 3 sessions in the UI and approve the preview, then the assistant calls `get_approved` and gets that exact text. Requests expire after 10 minutes. See [docs/threat-model.md](docs/threat-model.md).

## Facts

A fact is one short, cited sentence about you: a preference, a project, a decision, or a person you work with. A local Ollama model reads your sessions and writes the facts. Approved exports start with the facts of the approved sessions.

1. Install [Ollama](https://ollama.com) and pull a local model: `ollama pull <model>`.
2. Set the model in `~/.carryover/config.toml`:

```toml
[facts]
model = "<model>"                 # required
auto = false                      # true: run facts in the background after each Stop hook pull
url = "http://127.0.0.1:11434"    # only http://127.0.0.1:<port> or http://[::1]:<port>
num_ctx = 16384                   # model context size
chunk_chars = 24000               # characters per model call
max_chunks = 6                    # model calls per session (newest turns first)
timeout_secs = 300
```

3. Run `carryover facts` (all pending sessions) or `carryover facts --session cc:<id>`. `--model` overrides the config. The UI facts page has a "Run facts now" button.

Facts go to `~/.carryover/facts.jsonl` and the index. A new fact can supersede an old one. If Ollama is not running, sessions stay pending and the next run takes them. Ollama cloud models (names like `x:cloud` or `x-cloud`, or models that Ollama reports as remote) are refused: they send text off your Mac. Private sessions are skipped.

## Store

The store is `~/.carryover`. Set `CARRYOVER_HOME` to use another folder. Carryover reads sessions from `~/.claude/projects`. Set `CARRYOVER_CLAUDE_ROOT` to read from another folder.

## Acceptable use

For moving your own history between assistants. Do not use exported data to train models. The provider terms forbid it.

Not for protected health information (PHI). Carryover is not HIPAA compliant, and the providers you export to may not sign a BAA.

## Evals

`evals/` holds a small Python harness that scores answers, citations and leaks against an `eval-mode` build, with a public synthetic set generated at run time. See [evals/README.md](evals/README.md).
