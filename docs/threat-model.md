# Carryover threat model

Carryover keeps your Claude Code sessions on your Mac. It sends at most 3 sessions to another LLM, and only after you approve the exact text. This page says what it protects, from whom, and how.

## What we protect

- Session text: your prompts, the answers and tool output.
- Facts that Carryover derives from sessions.
- Secrets inside sessions: API keys, tokens, private keys, emails, phone numbers.

## From whom

1. **Web pages in your browser.** A page can try to send requests to the local UI (CSRF), point its own host name at 127.0.0.1 (DNS rebinding), or show the UI in a frame (clickjacking).
2. **Other local processes and users** on the same Mac.
3. **An MCP client or a prompt-injected model** that asks for more context than it should.
4. **The provider that gets an export.**
5. **Hostile text inside a transcript.** A session can contain HTML or script.
6. **The supply chain.** A dependency can add network code.

## How

| Threat | Control |
|---|---|
| CSRF from a web page | Every POST needs the `carryover_auth` cookie (`SameSite=Strict`, `HttpOnly`), a per-run `csrf` form field, and, when the browser sends them, an `Origin` of the UI itself and `Sec-Fetch-Site: same-origin`. |
| DNS rebinding | The UI refuses any `Host` that is not `127.0.0.1:<port>` or `localhost:<port>`. It binds to 127.0.0.1 only. |
| Clickjacking | `X-Frame-Options: DENY` and CSP `frame-ancestors 'none'`. |
| Stolen UI link | The start token in `?t=` is random per run. It turns into a cookie, and the UI redirects to a URL without it. Tokens are compared in constant time. |
| Other local processes | The store folder is `0700`. `ui.json` (port and token) is `0600`. MCP runs over stdio only and opens no port. |
| MCP client asks for too much | A request only creates a pending entry. Nothing leaves until you approve it in the UI. Limits: 3 sessions per export, 500 characters for the query and the reason, 5 pending requests per client, 200,000 characters per pack. Requests and approved content expire after 10 minutes. The MCP answer never lists session IDs before approval. |
| Text differs from what you saw | The approve form carries the preview hash. Approval fails if the pack changed after the preview, so the sent text is the previewed text, byte for byte. |
| Secrets in an export | Export redaction uses every pattern. A second scan of the rendered pack must find nothing, or the export is blocked (fail closed). Any render error also blocks. |
| Provider gets the export | Only approved text leaves. Every create, approve, block, send, paste and expiry goes into the audit log, with the sha256 and byte count of the text. |
| Hostile transcript text | The UI escapes all session text. CSP `default-src 'none'; style-src 'self'` blocks scripts and inline styles. |
| Supply chain | `deny.toml` bans HTTP clients and allows `hyper` only under `axum` and `hyper-util`. `#![forbid(unsafe_code)]` in every crate. `Cargo.lock` is committed and builds use `--locked`. |

## Out of scope

- Root access or malware on the Mac.
- FileVault turned off. A later version warns about it.
- What a provider keeps after an export.
- Text that you copy by hand from the preview page. The audit log does not see it.
