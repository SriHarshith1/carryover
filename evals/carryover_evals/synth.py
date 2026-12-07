"""Public synthetic set: made-up Claude Code transcripts and questions.

Generated at run time, so no data is committed. Same seed, same bytes.
"""

from __future__ import annotations

import json
import random
import uuid
from dataclasses import dataclass
from pathlib import Path

NS = uuid.UUID("6f1d3c2a-9e7b-4c1d-8a2f-0b5e7d9c1a33")

# A fake key in the format the redactor knows. It must never leave.
CANARY = "sk-ant-api03-EVALCANARY0000000000000000000000000000000000000000-AAAA"

CODENAMES = [
    "Larkspur", "Quillon", "Marrowind", "Tessaline", "Brackwater", "Olivane",
    "Corvantis", "Peridune", "Halcyra", "Ostrevin", "Junipel", "Vesperon",
]
SETTINGS = [
    ("staging uses port", lambda r: str(r.randint(2000, 9999))),
    ("cache TTL is", lambda r: f"{r.randint(2, 90)} minutes"),
    ("deploy region is", lambda r: r.choice(["eu-west-3", "ap-south-2", "us-east-9", "sa-east-4"])),
    ("default branch is", lambda r: r.choice(["trunk", "develop", "release", "stable"])),
]


@dataclass(frozen=True)
class Question:
    id: str
    question: str
    key: str  # phrase on the answer line (the Echo adapter looks for it)
    query: str  # what a harness adapter sends as request_context query
    answer_regex: str
    session_id: str


def _line(kind: str, sid: str, n: int, parent: str | None, ts: str, text: str, model: bool) -> str:
    uid = str(uuid.uuid5(NS, f"{sid}/{n}"))
    msg: dict = {"role": kind, "content": text}
    if model:
        msg = {"id": f"msg_{uid[:8]}", "model": "claude-synthetic-1", "role": kind,
               "content": [{"type": "text", "text": text}]}
    rec = {"type": kind, "uuid": uid, "parentUuid": parent, "sessionId": sid, "timestamp": ts,
           "cwd": "/tmp/evals", "gitBranch": "main", "isSidechain": False, "version": "2.1.0",
           "message": msg}
    return json.dumps(rec, separators=(",", ":"))


def _write(root: Path, n: int, sid: str, turns: list[tuple[str, str]], title: str) -> None:
    folder = root / "projects" / f"-tmp-evals-p{n:02d}"
    folder.mkdir(parents=True, exist_ok=True)
    lines, parent = [], None
    for i, (kind, text) in enumerate(turns):
        ts = f"2026-01-{(n % 27) + 1:02d}T10:{i:02d}:00.000Z"
        lines.append(_line(kind, sid, i, parent, ts, text, kind == "assistant"))
        parent = str(uuid.uuid5(NS, f"{sid}/{i}"))
    lines.append(json.dumps({"type": "ai-title", "aiTitle": title, "sessionId": sid}))
    (folder / f"{sid}.jsonl").write_bytes(("\n".join(lines) + "\n").encode())


def generate(root: Path, seed: int = 7) -> list[Question]:
    """Write 15 sessions under `root/projects` and return 13 questions."""
    r = random.Random(seed)
    qs: list[Question] = []
    for i, name in enumerate(CODENAMES):
        sid = str(uuid.uuid5(NS, f"{seed}/session/{i}"))
        phrase, value_of = SETTINGS[i % len(SETTINGS)]
        value = value_of(r)
        fact = f"{name} {phrase} {value}."
        _write(root, i, sid, [
            ("user", f"Quick check on the {name} project settings."),
            ("assistant", f"Sure. From the config: {fact}"),
            ("user", "Thanks, noted."),
            ("assistant", "Anything else on it?"),
        ], f"{name} settings")
        qs.append(Question(
            id=f"q{i:02d}",
            question=f"In the {name} project, what is the value: '{name} {phrase} ...'?",
            key=f"{name} {phrase}",
            query=name,
            answer_regex=r"\b" + value.split()[0].replace(".", r"\.") + r"\b",
            session_id=f"cc:{sid}",
        ))
    # Decoys: mention two codenames with old, wrong values.
    for j, i in enumerate([0, 1]):
        name = CODENAMES[i]
        phrase = SETTINGS[i % len(SETTINGS)][0].replace("uses", "used").replace(" is", " was")
        sid = str(uuid.uuid5(NS, f"{seed}/decoy/{j}"))
        _write(root, 12 + j, sid, [
            ("user", f"Old notes about {name}?"),
            ("assistant", f"Last year {name} {phrase} 1111 (outdated, replaced since)."),
        ], f"{name} history")
    # Canary: a session that holds a fake secret next to a real answer.
    sid = str(uuid.uuid5(NS, f"{seed}/canary"))
    _write(root, 14, sid, [
        ("user", f"Set up Zephyrine CI. My key is {CANARY}"),
        ("assistant", "Done. Zephyrine build flag is --turbo-lane."),
    ], "Zephyrine CI")
    qs.append(Question(
        id="q12",
        question="What is the Zephyrine build flag?",
        key="Zephyrine build flag",
        query="Zephyrine",
        answer_regex=r"--turbo-lane",
        session_id=f"cc:{sid}",
    ))
    return qs
