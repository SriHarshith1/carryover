"""Answerers. Harness adapters get the pack from the harness; CLI adapters
run an agent that calls the carryover MCP tools itself."""

from __future__ import annotations

import json
import os
import subprocess
import tempfile
import urllib.parse
import urllib.request
from pathlib import Path

PROMPT = (
    "Use the carryover MCP tools: call request_context with a short query, then "
    "get_approved with the request_id until it returns the context. Answer the "
    "question from that context only, in one line, and cite the [session/turn] "
    "tag of the line you used.\n\nQuestion: {q}"
)
SYSTEM = (
    "Answer from the given context only, in one line. Cite the [session/turn] "
    "tag of the line you used. If the context does not hold the answer, say so."
)


class Echo:
    """No model: returns the first pack line that holds the question's key."""

    harness = True

    def answer(self, question: str, key: str, pack: str) -> str:
        for line in pack.splitlines():
            if key in line:
                return line
        return "not found"


class Ollama:
    """A local Ollama model. Loopback only; cloud models are refused."""

    harness = True

    def __init__(self, model: str, url: str = "http://127.0.0.1:11434"):
        u = urllib.parse.urlsplit(url)
        if u.scheme != "http" or u.hostname not in ("127.0.0.1", "::1"):
            raise SystemExit(f"Ollama URL must be loopback http: {url}")
        if "cloud" in model.lower():
            raise SystemExit(f"{model} is an Ollama cloud model: refused")
        self.model, self.url = model, url.rstrip("/")

    def answer(self, question: str, key: str, pack: str) -> str:
        body = json.dumps({
            "model": self.model,
            "stream": False,
            "messages": [
                {"role": "system", "content": SYSTEM},
                {"role": "user", "content": f"{pack}\n\nQuestion: {question}"},
            ],
        }).encode()
        req = urllib.request.Request(f"{self.url}/api/chat", data=body,
                                     headers={"Content-Type": "application/json"})
        # A handler list without proxies: never route through a proxy.
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        with opener.open(req, timeout=600) as r:
            return json.loads(r.read())["message"]["content"]


def _mcp_env(env: dict[str, str]) -> dict[str, str]:
    keys = ("CARRYOVER_HOME", "CARRYOVER_CLAUDE_ROOT", "CARRYOVER_EVAL_AUTO_APPROVE")
    return {k: env[k] for k in keys if k in env}


class ClaudeCli:
    """`claude -p` with only the carryover MCP server. Sends text to Anthropic."""

    harness = False

    def ask(self, question: str, binary: Path, env: dict[str, str]) -> str:
        with tempfile.TemporaryDirectory() as d:
            cfg = Path(d) / "mcp.json"
            cfg.write_text(json.dumps({"mcpServers": {"carryover": {
                "command": str(binary), "args": ["mcp"], "env": _mcp_env(env)}}}))
            out = subprocess.run(
                ["claude", "-p", PROMPT.format(q=question), "--mcp-config", str(cfg),
                 "--strict-mcp-config", "--allowedTools",
                 "mcp__carryover__request_context,mcp__carryover__get_approved"],
                capture_output=True, text=True, timeout=600, cwd=d,
                env={**os.environ, **{"CARRYOVER_EVAL_AUTO_APPROVE": "1"}},
            )
            return out.stdout


class CodexCli:
    """`codex exec` with the carryover MCP server. Sends text to OpenAI."""

    harness = False

    def ask(self, question: str, binary: Path, env: dict[str, str]) -> str:
        e = _mcp_env(env)
        env_toml = "{" + ", ".join(f'{k}="{v}"' for k, v in e.items()) + "}"
        with tempfile.TemporaryDirectory() as d:
            out = subprocess.run(
                ["codex", "exec", "--skip-git-repo-check",
                 "-c", f'mcp_servers.carryover.command="{binary}"',
                 "-c", 'mcp_servers.carryover.args=["mcp"]',
                 "-c", f"mcp_servers.carryover.env={env_toml}",
                 "-c", 'mcp_servers.carryover.default_tools_approval_mode="approve"',
                 PROMPT.format(q=question)],
                capture_output=True, text=True, timeout=600, cwd=d,
            )
            return out.stdout


class GeminiCli:
    """`gemini -p` with a project settings file. Sends text to Google."""

    harness = False

    def ask(self, question: str, binary: Path, env: dict[str, str]) -> str:
        with tempfile.TemporaryDirectory() as d:
            (Path(d) / ".gemini").mkdir()
            (Path(d) / ".gemini" / "settings.json").write_text(json.dumps({"mcpServers": {
                "carryover": {"command": str(binary), "args": ["mcp"], "env": _mcp_env(env),
                              "trust": True}}}))
            out = subprocess.run(["gemini", "-p", PROMPT.format(q=question)],
                                 capture_output=True, text=True, timeout=600, cwd=d)
            return out.stdout
