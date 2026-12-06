# carryover

Carryover copies your Claude Code sessions into a local store. It cleans the text and keeps it searchable. You can use it to move your own history between assistants.

Nothing leaves your Mac in this version. Carryover makes no network calls.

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
```

`hook install --write` keeps your existing hooks. It saves a backup first as `settings.json.carryover-backup`. The Stop hook (`carryover hook stop`) pulls each session when it ends. It never prints and never fails a session.

## Store

The store is `~/.carryover`. Set `CARRYOVER_HOME` to use another folder. Carryover reads sessions from `~/.claude/projects`. Set `CARRYOVER_CLAUDE_ROOT` to read from another folder.

## Acceptable use

For moving your own history between assistants. Do not use exported data to train models. The provider terms forbid it.

Not for protected health information (PHI). Carryover is not HIPAA compliant, and the providers you export to may not sign a BAA.
