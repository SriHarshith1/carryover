# Carryover threat model

Carryover keeps your Claude Code sessions on your Mac. It sends at most 3 sessions to another LLM, and only after you approve the exact text. This page says what it protects, from whom, and how.

## What we protect

- Session text: your prompts, the answers and tool output.
- Facts that Carryover derives from sessions.
- Secrets inside sessions: API keys, tokens, private keys, emails, phone numbers.

## From whom

1. **Web pages in your browser.** A page can try to send requests to the local UI (CSRF), point its own host name at 127.0.0.1 (DNS rebinding), or show the UI in a frame (clickjacking).
2. **Other local users** on the same Mac, and processes that run as them.
3. **An MCP client or a prompt-injected model** that asks for more context than it should.
4. **The provider that gets an export.**
5. **Hostile text inside a transcript.** A session can contain HTML or script.
6. **The supply chain.** A dependency can add network code.

## How

| Threat | Control |
|---|---|
| CSRF from a web page | Every POST needs the `carryover_auth` cookie (`SameSite=Strict`, `HttpOnly`), a per-run `csrf` form field, and, when the browser sends them, an `Origin` of the UI itself and `Sec-Fetch-Site: same-origin`. `Origin: null` is accepted only together with `Sec-Fetch-Site: same-origin`. |
| DNS rebinding | The UI refuses any `Host` that is not `<label>.localhost:<port>` (a random label per run) or the fallback `127.0.0.1:<port>`. Plain `localhost` is refused. It binds to 127.0.0.1 only. |
| Cookie sent to other local ports | Browsers keep cookies by host, not by port. The UI URL uses a random per-run host `<label>.localhost`, and the cookie is host-only, so a server on another loopback port does not get it (it does not know the label). If you open the printed `127.0.0.1` fallback URL instead, the cookie is set for `127.0.0.1` and other loopback ports can get it again. |
| Clickjacking | `X-Frame-Options: DENY` and CSP `frame-ancestors 'none'`. |
| Stolen UI link | The start token in `?t=` is random per run. It turns into a cookie, and the UI redirects to a URL without it. Tokens are compared in constant time. The link stays valid until the UI process stops: anyone who gets the full link while the UI runs can open it. |
| Other local users | The store folder is `0700`. `ui.json` (port and token) is `0600`. MCP runs over stdio only and opens no port. |
| MCP client asks for too much | A request only creates a pending entry. Nothing leaves until you approve it in the UI. Limits: 3 sessions per export, 500 characters for the query and the reason, 5 pending requests per client, 200,000 characters per pack. Requests and approved content expire after 10 minutes. Expiry is lazy: it happens at the next gate call (a UI page load or an MCP call), so an expired request can sit in the database until then, but it is never sent. The MCP answer never lists session IDs before approval. |
| Text differs from what you saw | The approve form carries the preview hash. Approval fails if the pack changed after the preview, so the sent text is the previewed text, byte for byte. |
| Secrets in an export | Export redaction uses every pattern. A second scan of the rendered pack must find nothing, or the export is blocked (fail closed). Any render error also blocks. |
| Provider gets the export | Only approved text leaves. Every create, approve, block, send, paste and expiry goes into the audit log. Only the approve, send and paste lines carry the sha256 and byte count of the text; the others have no text to hash. A request is bound to the MCP client that made it: another client gets "unknown request". |
| Hostile transcript text | The UI escapes all session text. CSP `default-src 'none'; style-src 'self'` blocks scripts and inline styles. |
| Session text sent off the Mac by facts | The Ollama client is the only network code. It is plain `std::net` HTTP to `127.0.0.1` or `::1` only (no DNS, no TLS, no proxy, no redirects, `OLLAMA_HOST` ignored), and it checks that the peer is loopback. Ollama cloud models are refused by name and when `/api/show` reports a remote model. |
| Prompt injection in session text | Session text goes only to the local model. The model's reply must match the fact schema and cite a turn of the chunk it saw. The worst case is a wrong fact. Facts leave only inside an approved, redacted export, and you see them in the preview. |
| Supply chain | `deny.toml` bans HTTP clients and allows `hyper` only under `axum` and `hyper-util`. `#![forbid(unsafe_code)]` in every crate. `Cargo.lock` is committed and builds use `--locked`. |

## Limits

- **Processes that run as you can read the store.** `0700` and `0600` stop other users only. An assistant with file or shell tools (Claude Code and Gemini CLI have them) can read `~/.carryover` directly. This skips the gate and writes no audit line. It can also read the UI token in `ui.json` and approve its own request. The gate controls the MCP channel only. To close this path, block `~/.carryover` in the assistant. In Claude Code, add deny rules such as `Read(~/.carryover/**)` and deny Bash commands that touch that folder. In Gemini CLI, use its sandbox.
- **The `127.0.0.1` fallback URL.** It exists for browsers that cannot open `*.localhost` (Safari support is not verified; test it by hand). With it, the cookie goes to every loopback port again (see the table). Use the `.localhost` URL when your browser can open it.
- **The clipboard.** A paste pack is cleared after 2 minutes, or when the UI stops (Ctrl-C, SIGTERM, SIGHUP), if the clipboard still holds it. A kill with SIGKILL leaves it.

## Out of scope

- Root access or malware on the Mac.
- FileVault turned off. A later version warns about it.
- What a provider keeps after an export.
- Text that you copy by hand from the preview page. The audit log does not see it.
