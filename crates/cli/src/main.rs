#![forbid(unsafe_code)]

use anyhow::{Result, anyhow};
use carryover_adapters::{ClaudeCode, source_session};
use carryover_cli::pull::{pull_all, pull_one};
use carryover_format::{SessionId, main_thread};
use carryover_store::Store;
use clap::{Parser, Subcommand};

#[cfg(not(feature = "eval-mode"))]
const VERSION: &str = env!("CARGO_PKG_VERSION");
#[cfg(feature = "eval-mode")]
const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), "+eval-mode");

#[derive(Parser)]
#[command(
    name = "carryover",
    version = VERSION,
    about = "Local store for AI chat sessions"
)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Copy sessions from Claude Code into the local store
    Pull {
        #[arg(long, conflicts_with = "session", required_unless_present = "session")]
        all: bool,
        /// Pull one session by its source id
        #[arg(long)]
        session: Option<String>,
    },
    /// Full-text search over stored sessions
    Search {
        query: String,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Claude Code hook support
    Hook {
        #[command(subcommand)]
        action: HookCmd,
    },
    /// MCP server on stdio (tools: request_context, get_approved)
    Mcp,
    /// Open the UI export page for 1-3 sessions (the copy needs your click)
    Pack {
        #[arg(required = true, num_args = 1..)]
        ids: Vec<String>,
        /// Do not open the browser
        #[arg(long)]
        no_open: bool,
    },
    /// Local UI on 127.0.0.1: approve requests, browse sessions, export
    Ui {
        /// Port to listen on (0 picks a free one)
        #[arg(long, default_value_t = 0)]
        port: u16,
        /// Do not open the browser
        #[arg(long)]
        no_open: bool,
    },
    /// Extract facts from pending sessions with a local Ollama model
    Facts {
        /// Only this session (a carryover id, e.g. cc:...)
        #[arg(long)]
        session: Option<String>,
        /// Ollama model (overrides [facts] model in config.toml)
        #[arg(long)]
        model: Option<String>,
        /// Print nothing and always exit 0 (used by the Stop hook)
        #[arg(long)]
        quiet: bool,
    },
    /// Print a stored session
    Show {
        id: String,
        #[arg(long)]
        all_branches: bool,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum HookCmd {
    /// Run as a Claude Code Stop hook (reads the hook JSON on stdin; always exits 0)
    Stop,
    /// Print or write the Stop hook entry for Claude Code settings.json
    Install {
        /// Merge into settings.json (a backup is written first)
        #[arg(long)]
        write: bool,
    },
}

fn main() {
    let cli = match Cli::try_parse() {
        Ok(c) => c,
        Err(e) => {
            // Claude Code reads exit code 2 from a Stop hook as "block". A hook
            // entry can outlive a CLI change, so the hook never exits non-zero.
            let args: Vec<String> = std::env::args().skip(1).take(2).collect();
            if args == ["hook", "stop"] {
                std::process::exit(0);
            }
            let _ = e.print();
            std::process::exit(if e.use_stderr() { 1 } else { 0 });
        }
    };
    // An eval build auto-approves: keep it away from the real hook and UI.
    // `hook stop` must still exit 0, or Claude Code blocks the session end.
    if carryover_mcp::EVAL_MODE
        && matches!(
            cli.command,
            Cmd::Hook {
                action: HookCmd::Stop
            }
        )
    {
        carryover_store::log_event(&carryover_store::Store::home(), "eval_build_refused", &[]);
        std::process::exit(0);
    }
    if carryover_mcp::EVAL_MODE
        && matches!(
            cli.command,
            Cmd::Hook { .. } | Cmd::Ui { .. } | Cmd::Pack { .. }
        )
    {
        eprintln!("eval-mode build: not for daily use");
        std::process::exit(2);
    }
    if let Cmd::Hook { action } = &cli.command {
        match action {
            HookCmd::Stop => carryover_cli::hook::run_stop(),
            HookCmd::Install { write } => match carryover_cli::hook::install(*write) {
                Ok(out) => println!("{out}"),
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            },
        }
        return;
    }
    if let Cmd::Facts {
        session,
        model,
        quiet,
    } = &cli.command
    {
        std::process::exit(facts_cmd(session.as_deref(), model.as_deref(), *quiet));
    }
    if let Err(e) = run(cli) {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

fn facts_cmd(session: Option<&str>, model: Option<&str>, quiet: bool) -> i32 {
    use carryover_cli::facts::{failure, ollama_line, run_facts};
    let res = run_facts(&Store::home(), session, model);
    if quiet {
        return 0;
    }
    match res {
        Ok(r) => {
            println!("{}", r.summary());
            if let Some(kind) = r.ollama {
                println!("{}", ollama_line(kind));
                return 2;
            }
            0
        }
        Err(e) => {
            let (msg, code) = failure(&e);
            println!("{msg}");
            code
        }
    }
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn run(cli: Cli) -> Result<()> {
    let mut store = Store::open(&Store::home())?;
    let adapter = ClaudeCode::from_env();
    match cli.command {
        Cmd::Hook { .. } | Cmd::Facts { .. } => unreachable!("handled in main"),
        Cmd::Ui { port, no_open } => {
            drop(store);
            carryover_ui::run_blocking(Store::home(), port, !no_open, "/")?;
        }
        Cmd::Pack { ids, no_open } => {
            if ids.len() > carryover_gate::MAX_SESSIONS {
                return Err(anyhow!("at most 3 sessions per export"));
            }
            for id in &ids {
                SessionId::parse(id).map_err(|_| anyhow!("not a session id: {id}"))?;
            }
            drop(store);
            let path = format!("/export?sessions={}", ids.join(","));
            carryover_ui::run_blocking(Store::home(), 0, !no_open, &path)?;
        }
        Cmd::Mcp => {
            let gate = carryover_gate::Gate::new(&store, carryover_clean::Redactor::builtin());
            if let Err(e) =
                carryover_mcp::serve(std::io::stdin().lock(), std::io::stdout().lock(), &gate)
            {
                carryover_cli::log::log_event(
                    store.root(),
                    "mcp_error",
                    &[("kind", &format!("{:?}", e.kind()))],
                );
                return Err(e.into());
            }
        }
        Cmd::Pull {
            all: _,
            session: Some(id),
        } => {
            let ok = (1..=64).contains(&id.len())
                && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
            if !ok {
                return Err(anyhow!("invalid session id"));
            }
            let path = adapter
                .root
                .read_dir()?
                .flatten()
                .map(|d| d.path().join(format!("{id}.jsonl")))
                .filter(|p| p.is_file())
                .max_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
                .ok_or_else(|| anyhow!("no source session {id}"))?;
            let s = source_session(&path)?.ok_or_else(|| anyhow!("no source session {id}"))?;
            let (_, id) = pull_one(&mut store, &adapter, &s)?;
            println!("pulled {}", id.as_str());
        }
        Cmd::Pull { .. } => {
            let r = pull_all(&mut store, &adapter)?;
            println!(
                "written {}, unchanged {}, partial {}, skipped {}, missing {}",
                r.written, r.unchanged, r.partial, r.skipped, r.missing
            );
        }
        Cmd::Search { query, limit } => {
            for h in store.search(&query, limit)? {
                println!(
                    "{}  {}  {}",
                    h.session.as_str(),
                    one_line(h.title.as_deref().unwrap_or("")),
                    one_line(&h.snippet)
                );
            }
        }
        Cmd::Show {
            id,
            all_branches,
            json,
        } => {
            let sid: SessionId = serde_json::from_value(serde_json::Value::String(id.clone()))?;
            let (session, mut turns) = store
                .session(&sid)?
                .ok_or_else(|| anyhow!("no session {id}"))?;
            let shown: Vec<&carryover_format::Turn> = if all_branches {
                turns.sort_by_key(|t| t.ts);
                turns.iter().collect()
            } else {
                main_thread(&turns, session.leaf.as_deref())
            };
            for t in shown {
                if json {
                    println!("{}", serde_json::to_string(t)?);
                } else {
                    let role = serde_json::to_value(&t.role)?;
                    println!("[{}] {}", role.as_str().unwrap_or(""), t.text);
                }
            }
        }
    }
    Ok(())
}
