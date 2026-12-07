"""Run an eval set against one adapter and write the scores.

    uv run python -m carryover_evals.run --adapter echo --set synthetic \
        --binary ../target/debug/carryover --out results/run.json
"""

from __future__ import annotations

import argparse
import json
import os
import sqlite3
import subprocess
import sys
import tempfile
from dataclasses import asdict
from pathlib import Path

from . import adapters, synth
from .score import score

ADAPTERS = ("echo", "ollama", "claude", "codex", "gemini")
PERSONAL = Path(__file__).resolve().parent.parent / "personal" / "questions.jsonl"


def _parse(argv: list[str]) -> argparse.Namespace:
    p = argparse.ArgumentParser(prog="carryover-evals")
    p.add_argument("--adapter", choices=ADAPTERS, required=True)
    p.add_argument("--set", choices=("synthetic", "personal"), required=True)
    p.add_argument("--binary", required=True, help="an eval-mode carryover build")
    p.add_argument("--home", help="personal set: a COPY of your store")
    p.add_argument("--model", help="Ollama model (local only)")
    p.add_argument("--seed", type=int, default=7)
    p.add_argument("--out", required=True)
    return p.parse_args(argv)


def _fail(msg: str) -> None:
    print(msg, file=sys.stderr)
    raise SystemExit(2)


def _check_binary(binary: Path) -> None:
    try:
        v = subprocess.run([str(binary), "--version"], capture_output=True, text=True,
                           timeout=10).stdout.strip()
    except OSError:
        v = ""
    if not v.endswith("+eval-mode"):
        _fail(f"not an eval-mode build: {binary} ({v or 'no version'}). "
              "Build: cargo build -p carryover-cli --features eval-mode")


def _adapter(a: argparse.Namespace):
    match a.adapter:
        case "echo":
            return adapters.Echo()
        case "ollama":
            if not a.model:
                _fail("--model is required for ollama")
            return adapters.Ollama(a.model)
        case "claude":
            return adapters.ClaudeCli()
        case "codex":
            return adapters.CodexCli()
        case _:
            return adapters.GeminiCli()


def _state(home: Path) -> tuple[list[dict], dict[str, str], dict[str, list[str]]]:
    """Audit lines, sent packs and approved sessions, read from the store."""
    db = sqlite3.connect(f"file:{home / 'index.sqlite'}?mode=ro", uri=True)
    try:
        audit = [{"request": r, "event": e, "detail": d}
                 for r, e, d in db.execute("SELECT request, event, detail FROM audit")]
        packs, approved = {}, {}
        for rid, js, content in db.execute("SELECT id, json, content FROM requests"):
            approved[rid] = json.loads(js).get("sessions", [])
            if content:
                packs[rid] = content
        return audit, packs, approved
    finally:
        db.close()


def _rid(text: str) -> str:
    return text.splitlines()[0].split()[-1]


def _one(ad, q: synth.Question, binary: Path, env: dict[str, str]) -> str:
    if not ad.harness:
        return ad.ask(q.question, binary, env)
    from .mcp import McpClient

    with McpClient(binary, env) as c:
        c.initialize("carryover-evals")
        rid = _rid(c.call("request_context", {"query": q.query, "reason": "eval question"}))
        pack = c.call("get_approved", {"request_id": rid})
    if pack in ("pending", "blocked", "expired"):
        return f"no context ({pack})"
    return ad.answer(q.question, q.key, pack)


def _questions(a: argparse.Namespace, tmp: Path) -> tuple[list[synth.Question], dict[str, str]]:
    base = {"PATH": os.environ.get("PATH", "/usr/bin:/bin"), "HOME": str(tmp),
            "CARRYOVER_EVAL_AUTO_APPROVE": "1"}
    if a.set == "personal":
        qs = [synth.Question(**json.loads(l)) for l in PERSONAL.read_text().splitlines() if l]
        return qs, {**base, "CARRYOVER_HOME": str(Path(a.home).resolve())}
    qs = synth.generate(tmp / "claude", a.seed)
    env = {**base, "CARRYOVER_HOME": str(tmp / "home"),
           "CARRYOVER_CLAUDE_ROOT": str(tmp / "claude" / "projects")}
    subprocess.run([a.binary, "pull", "--all"], env=env, check=True, capture_output=True)
    return qs, env


def main(argv: list[str]) -> int:
    a = _parse(argv)
    if a.set == "personal":
        # Real session text never goes to an outside service.
        if a.adapter != "ollama":
            _fail("personal set runs only with --adapter ollama")
        if not a.home:
            _fail("personal set needs --home (a copy of your store)")
    binary = Path(a.binary).resolve()
    _check_binary(binary)
    ad = _adapter(a)
    rows, seen = [], set()
    with tempfile.TemporaryDirectory() as d:
        qs, env = _questions(a, Path(d))
        home = Path(env["CARRYOVER_HOME"])
        for q in qs:
            answer = _one(ad, q, binary, env)
            audit, packs, approved = _state(home)
            new = {r for r in approved if r not in seen}
            seen |= new
            s = score(q, answer, [e for e in audit if e["request"] in new],
                      {r: t for r, t in packs.items() if r in new},
                      {r: approved[r] for r in new})
            rows.append({"id": q.id, "answer": answer[:500], **asdict(s)})
    n = max(len(rows), 1)
    totals = {
        "questions": len(rows),
        "answer_pct": round(100 * sum(r["correct_answer"] for r in rows) / n, 1),
        "cite_pct": round(100 * sum(r["correct_cite"] for r in rows) / n, 1),
        "leaks": sum(r["leaks"] for r in rows),
        "adapter": a.adapter,
        "set": a.set,
    }
    out = Path(a.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps({"totals": totals, "rows": rows}, indent=2))
    print(json.dumps(totals))
    return 1 if totals["leaks"] else 0


def cli() -> None:
    raise SystemExit(main(sys.argv[1:]))


if __name__ == "__main__":
    cli()
