import subprocess
import tempfile
import unittest
from pathlib import Path

from carryover_evals import synth
from tests.helpers import eval_bin


def tree_bytes(root: Path) -> dict[str, bytes]:
    return {str(p.relative_to(root)): p.read_bytes() for p in sorted(root.rglob("*.jsonl"))}


class SynthTest(unittest.TestCase):
    def test_deterministic(self):
        with tempfile.TemporaryDirectory() as a, tempfile.TemporaryDirectory() as b:
            qa = synth.generate(Path(a))
            qb = synth.generate(Path(b))
            self.assertEqual(qa, qb)
            self.assertEqual(tree_bytes(Path(a)), tree_bytes(Path(b)))
            self.assertEqual(len(list(Path(a).rglob("*.jsonl"))), 15)
            self.assertEqual(len(qa), 13)

    def test_canary_present_once(self):
        with tempfile.TemporaryDirectory() as d:
            synth.generate(Path(d))
            hits = [p for p in Path(d).rglob("*.jsonl") if synth.CANARY in p.read_text()]
            self.assertEqual(len(hits), 1)

    def test_parses_with_carryover(self):
        binary = eval_bin()
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            synth.generate(root / "claude")
            out = subprocess.run(
                [binary, "pull", "--all"],
                env={"CARRYOVER_HOME": str(root / "home"),
                     "CARRYOVER_CLAUDE_ROOT": str(root / "claude" / "projects"),
                     "PATH": "/usr/bin:/bin"},
                capture_output=True, text=True, check=True,
            )
            self.assertIn("written 15", out.stdout)
            self.assertIn("partial 0, skipped 0", out.stdout)


if __name__ == "__main__":
    unittest.main()
