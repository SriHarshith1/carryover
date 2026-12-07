#![forbid(unsafe_code)]
//! MCP server over stdio: newline-delimited JSON-RPC 2.0. Two tools,
//! `request_context` and `get_approved`. Only JSON-RPC goes to stdout.

use carryover_gate::{Fetch, Gate, sanitize_client};
use serde_json::{Value, json};
use std::io::{BufRead, Write};

/// Lines longer than this are refused without parsing.
pub const MAX_LINE: usize = 1 << 20;
const VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const REQUEST_DESC: &str = "Ask the user to share up to 3 past sessions as context. Returns a request id at once. The user approves in the Carryover UI.";
const GET_DESC: &str =
    "Get the approved context for a request: the text, or pending, blocked or expired.";
const PENDING_HELP: &str = "The user must approve this request in the Carryover UI (run: carryover ui). Call get_approved with this request_id in about a minute.";

/// True in builds with the `eval-mode` feature (auto-approve possible).
pub const EVAL_MODE: bool = cfg!(feature = "eval-mode");

#[derive(Debug, Default)]
pub struct Server {
    client: Option<String>,
    /// Eval builds only, from `CARRYOVER_EVAL_AUTO_APPROVE=1`.
    auto_approve: bool,
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn result(id: Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn text(t: &str, is_error: bool) -> Value {
    json!({"content": [{"type": "text", "text": t}], "isError": is_error})
}

fn tools() -> Value {
    let schema = |props: &[&str]| {
        let p: serde_json::Map<String, Value> = props
            .iter()
            .map(|n| (n.to_string(), json!({"type": "string"})))
            .collect();
        json!({"type": "object", "properties": p, "required": props})
    };
    json!({"tools": [
        {"name": "request_context", "description": REQUEST_DESC, "inputSchema": schema(&["query", "reason"])},
        {"name": "get_approved", "description": GET_DESC, "inputSchema": schema(&["request_id"])},
    ]})
}

impl Server {
    /// Handle one line. `None` for notifications and client responses.
    pub fn handle(&mut self, gate: &Gate, line: &str) -> Option<Value> {
        if line.len() > MAX_LINE {
            return Some(error(Value::Null, -32600, "message too large"));
        }
        let msg: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => return Some(error(Value::Null, -32700, "parse error")),
        };
        let id = msg.get("id").cloned();
        let Some(method) = msg.get("method").and_then(Value::as_str) else {
            // A response from the client, or junk with an id.
            return id
                .filter(|_| msg.get("result").is_none() && msg.get("error").is_none())
                .map(|id| error(id, -32600, "invalid request"));
        };
        let id = id?; // notifications get no reply
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        Some(match method {
            "initialize" => {
                let asked = params["protocolVersion"].as_str().unwrap_or("");
                let v = VERSIONS
                    .iter()
                    .find(|v| **v == asked)
                    .unwrap_or(&VERSIONS[0]);
                // The first name sticks: a later initialize cannot take over
                // another client's requests.
                if self.client.is_none() {
                    let name = params["clientInfo"]["name"].as_str().unwrap_or("");
                    self.client = Some(sanitize_client(name));
                }
                result(
                    id,
                    json!({
                        "protocolVersion": v,
                        "capabilities": {"tools": {}},
                        "serverInfo": {"name": "carryover", "version": env!("CARGO_PKG_VERSION")},
                    }),
                )
            }
            "ping" => result(id, json!({})),
            "tools/list" => result(id, tools()),
            "tools/call" => self.call(gate, id, &params),
            _ => error(id, -32601, "method not found"),
        })
    }

    fn call(&self, gate: &Gate, id: Value, params: &Value) -> Value {
        let args = &params["arguments"];
        let s = |k: &str| args[k].as_str();
        match params["name"].as_str() {
            Some("request_context") => {
                let (Some(q), Some(r)) = (s("query"), s("reason")) else {
                    return error(id, -32602, "query and reason must be strings");
                };
                let client = self.client.as_deref().unwrap_or("unknown");
                match gate.request_context(client, q, r) {
                    Ok(rid) => {
                        #[cfg(feature = "eval-mode")]
                        if self.auto_approve {
                            let _ = gate.approve_suggested(&rid);
                        }
                        result(id, text(&format!("pending {rid}\n{PENDING_HELP}"), false))
                    }
                    Err(e) => result(id, text(&e.to_string(), true)),
                }
            }
            Some("get_approved") => {
                let Some(rid) = s("request_id") else {
                    return error(id, -32602, "request_id must be a string");
                };
                let client = self.client.as_deref().unwrap_or("unknown");
                match gate.get_approved(rid, client) {
                    Ok(Fetch::Pending) => result(id, text("pending", false)),
                    Ok(Fetch::Blocked) => result(id, text("blocked", false)),
                    Ok(Fetch::Expired) => result(id, text("expired", false)),
                    Ok(Fetch::Approved(t)) => result(id, text(&t, false)),
                    Err(e) => result(id, text(&e.to_string(), true)),
                }
            }
            _ => error(id, -32602, "unknown tool"),
        }
    }
}

/// Read one line of at most `MAX_LINE` bytes. A longer line is read to its
/// end and dropped. `None` at end of input.
fn read_line<R: BufRead>(r: &mut R, buf: &mut Vec<u8>) -> std::io::Result<Option<bool>> {
    buf.clear();
    let mut too_long = false;
    let mut any = false;
    loop {
        let chunk = r.fill_buf()?;
        if chunk.is_empty() {
            return Ok(any.then_some(too_long));
        }
        any = true;
        let (part, done) = match chunk.iter().position(|b| *b == b'\n') {
            Some(i) => (&chunk[..i], Some(i + 1)),
            None => (chunk, None),
        };
        if !too_long {
            if buf.len() + part.len() > MAX_LINE {
                too_long = true;
                buf.clear();
            } else {
                buf.extend_from_slice(part);
            }
        }
        let used = done.unwrap_or(chunk.len());
        r.consume(used);
        if done.is_some() {
            return Ok(Some(too_long));
        }
    }
}

pub fn serve<R: BufRead, W: Write>(
    mut input: R,
    mut output: W,
    gate: &Gate,
) -> std::io::Result<()> {
    let mut srv = Server {
        auto_approve: EVAL_MODE
            && std::env::var("CARRYOVER_EVAL_AUTO_APPROVE").as_deref() == Ok("1"),
        ..Server::default()
    };
    if srv.auto_approve {
        eprintln!("carryover: eval-mode auto-approve is ON");
    }
    let mut buf = Vec::new();
    while let Some(too_long) = read_line(&mut input, &mut buf)? {
        let reply = if too_long {
            Some(error(Value::Null, -32600, "message too large"))
        } else {
            let line = String::from_utf8_lossy(&buf);
            if line.trim().is_empty() {
                continue;
            }
            srv.handle(gate, line.trim_end_matches('\r'))
        };
        if let Some(v) = reply {
            serde_json::to_writer(&mut output, &v)?;
            output.write_all(b"\n")?;
            output.flush()?;
        }
    }
    Ok(())
}
