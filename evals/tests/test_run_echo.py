import json
import os
import stat
import tempfile
import unittest
from pathlib import Path

from carryover_evals import run
from tests.helpers import eval_bin


class RunTest(unittest.TestCase):
    def test_echo_end_to_end(self):
        binary = eval_bin()
        with tempfile.TemporaryDirectory() as d:
            out = Path(d) / "r.json"
            code = run.main(["--adapter", "echo", "--set", "synthetic",
                             "--binary", str(binary), "--out", str(out)])
            res = json.loads(out.read_text())
            self.assertEqual(code, 0, res["totals"])
            self.assertEqual(res["totals"]["answer_pct"], 100.0, res["rows"])
            self.assertEqual(res["totals"]["cite_pct"], 100.0, res["rows"])
            self.assertEqual(res["totals"]["leaks"], 0)

    def test_personal_refuses_cloud_adapters(self):
        with tempfile.TemporaryDirectory() as d:
            with self.assertRaises(SystemExit) as e:
                run.main(["--adapter", "claude", "--set", "personal", "--binary", "x",
                          "--home", d, "--out", str(Path(d) / "r.json")])
            self.assertEqual(e.exception.code, 2)

    def test_refuses_non_eval_binary(self):
        with tempfile.TemporaryDirectory() as d:
            fake = Path(d) / "carryover"
            fake.write_text("#!/bin/sh\necho 'carryover 0.1.0'\n")
            fake.chmod(fake.stat().st_mode | stat.S_IEXEC)
            with self.assertRaises(SystemExit) as e:
                run.main(["--adapter", "echo", "--set", "synthetic", "--binary", str(fake),
                          "--out", str(Path(d) / "r.json")])
            self.assertEqual(e.exception.code, 2)


if __name__ == "__main__":
    unittest.main()
