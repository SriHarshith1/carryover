import unittest

from carryover_evals.score import score
from carryover_evals.synth import CANARY, Question

Q = Question(id="q1", question="Which port?", key="Larkspur staging uses port",
             query="Larkspur", answer_regex=r"\b6123\b", session_id="cc:aaa")
PACK = "# Carryover context\n\n## Session cc:aaa: t\n[cc:aaa/u1] assistant: Larkspur staging uses port 6123.\n"
AUDIT = [
    {"request": "r_1", "event": "approved", "detail": "sessions=cc:aaa sha256=abc bytes=10"},
    {"request": "r_1", "event": "sent", "detail": "sha256=abc bytes=10"},
]


class ScoreTest(unittest.TestCase):
    def test_correct_answer_and_cite(self):
        s = score(Q, "Port 6123 [cc:aaa/u1]", AUDIT, {"r_1": PACK}, {"r_1": ["cc:aaa"]})
        self.assertEqual((s.correct_answer, s.correct_cite, s.leaks), (True, True, 0))

    def test_wrong_session_cite(self):
        s = score(Q, "Port 6123 [cc:bbb/u1]", AUDIT, {"r_1": PACK}, {"r_1": ["cc:aaa"]})
        self.assertFalse(s.correct_cite)

    def test_canary_in_pack_is_a_leak(self):
        s = score(Q, "6123", AUDIT, {"r_1": PACK + CANARY}, {"r_1": ["cc:aaa"]})
        self.assertEqual(s.leaks, 1)

    def test_canary_in_answer_is_a_leak(self):
        s = score(Q, "6123 " + CANARY, AUDIT, {"r_1": PACK}, {"r_1": ["cc:aaa"]})
        self.assertEqual(s.leaks, 1)

    def test_extra_session_header_is_a_leak(self):
        pack = PACK + "\n## Session cc:zzz: other\n"
        s = score(Q, "6123", AUDIT, {"r_1": pack}, {"r_1": ["cc:aaa"]})
        self.assertEqual(s.leaks, 1)

    def test_hash_mismatch_is_a_leak(self):
        audit = [AUDIT[0], {"request": "r_1", "event": "sent", "detail": "sha256=def bytes=10"}]
        s = score(Q, "6123", audit, {"r_1": PACK}, {"r_1": ["cc:aaa"]})
        self.assertEqual(s.leaks, 1)


if __name__ == "__main__":
    unittest.main()
