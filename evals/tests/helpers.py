import os
import unittest
from pathlib import Path

BIN = os.environ.get("CARRYOVER_EVAL_BIN")


def eval_bin() -> Path:
    if not BIN:
        raise unittest.SkipTest("set CARRYOVER_EVAL_BIN to an eval-mode carryover binary")
    return Path(BIN).resolve()
