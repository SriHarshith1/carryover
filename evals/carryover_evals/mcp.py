"""A minimal MCP stdio client for the eval binary."""

from __future__ import annotations

import json
import subprocess
from pathlib import Path


class McpClient:
    def __init__(self, binary: Path, env: dict[str, str]):
        self.binary, self.env, self._id = binary, env, 0

    def __enter__(self) -> "McpClient":
        self.p = subprocess.Popen([str(self.binary), "mcp"], stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                  env=self.env, text=True)
        return self

    def __exit__(self, *exc) -> None:
        assert self.p.stdin and self.p.stdout
        self.p.stdin.close()
        self.p.wait(timeout=10)
        self.p.stdout.close()

    def _ask(self, method: str, params: dict) -> dict:
        assert self.p.stdin and self.p.stdout
        self._id += 1
        msg = {"jsonrpc": "2.0", "id": self._id, "method": method, "params": params}
        self.p.stdin.write(json.dumps(msg) + "\n")
        self.p.stdin.flush()
        line = self.p.stdout.readline()
        if not line:
            raise RuntimeError("carryover mcp closed the pipe")
        return json.loads(line)

    def initialize(self, name: str) -> dict:
        return self._ask("initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                                        "clientInfo": {"name": name, "version": "1"}})

    def call(self, tool: str, args: dict) -> str:
        r = self._ask("tools/call", {"name": tool, "arguments": args})
        return r["result"]["content"][0]["text"]
