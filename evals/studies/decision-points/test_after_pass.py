"""Replay redacted records and counterexamples without a provider, commands or secrets."""

from copy import deepcopy
import unittest

from after_pass import analyze, signals, summary
from post_edit_report import load


class AfterPass(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.history = load()

    def test_independent_and_observable_windows_have_different_denominators(self):
        report = summary(self.history)
        self.assertEqual(report["signals"], {"clean": 2, "mixed": 3})
        for window, expected in (
            ("after_verified", (6, 6, 1, 5, 3, 39, 50, 434044)),
            ("after_clean", (2, 2, 0, 2, 1, 7, 8, 105787)),
            ("after_any", (4, 3, 1, 3, 2, 16, 16, 183117)),
        ):
            row = report[window]
            self.assertEqual(tuple(row[k] for k in (
                "runs", "verified_at_step", "lost_pass", "final_verified", "delivered", "requests", "calls", "tokens"
            )), expected)
        self.assertEqual(report["after_verified"]["tokens_by_decision"]["answer"], 24296)
        self.assertEqual(report["after_clean"]["next"], {"new_matches": 1, "answer": 1})

    def test_first_eligible_decision_follows_the_observation(self):
        django = analyze(self.history[3])
        self.assertEqual(django["after_verified"]["step"], 0)
        tail = django["after_clean"]
        self.assertEqual((tail["step"], tail["requests"], tail["tokens"]), (3, 6, 92487))
        self.assertEqual(tail["decisions"], {"new_matches": 4, "no_matches": 1, "unconfirmed": 1})
        self.assertFalse(django["delivered"])
        sphinx = analyze(self.history[5])
        self.assertEqual(sphinx["signals"], [(13, "clean")])  # Two passing calls in a single reply.
        self.assertEqual(sphinx["after_clean"]["tokens_by_decision"], {"answer": 13300})

    def test_mixed_groups_include_a_false_positive_and_a_later_loss(self):
        a, b = map(analyze, self.history[:2])
        self.assertEqual(a["signals"], [(1, "mixed"), (4, "mixed")])  # Runner plus example.
        self.assertFalse(a["after_any"]["verified_at_step"])
        self.assertTrue(a["delivered"])
        self.assertEqual(b["signals"], [(9, "mixed")])  # Passed and failed in the same group.
        self.assertTrue(b["after_any"]["lost_pass"])
        self.assertEqual(b["after_any"]["tokens_by_decision"]["regression"], 18370)
        self.assertIsNone(a["after_clean"])
        self.assertIsNone(b["after_clean"])

    def test_no_confirmed_next_request_or_no_positive_summary(self):
        steps = deepcopy(self.history[3]["steps"][:4])
        self.assertEqual(list(signals(steps[:3])), [(3, "unconfirmed")])
        for field, value in (("sent", False), ("stage", "local"), ("status", 403), ("step", 5)):
            tail = dict(steps[-1], **{field: value})
            self.assertEqual(list(signals(steps[:3] + [tail])), [(3, "unconfirmed")])
        for outcome in ("failed", "startup", "unknown", "ok"):
            steps[2]["actions"][0]["outcome"] = outcome
            self.assertEqual(list(signals(steps)), [])
        self.assertIsNone(analyze(self.history[6])["after_verified"])

    def test_grade_never_decides_whether_a_summary_was_visible(self):
        run = deepcopy(self.history[3])
        run.update(start="partial", arm="different", final_verified=False)
        run["grades"][1]["verified"] = False
        row = analyze(run)
        self.assertEqual(row["signals"], [(3, "clean")])
        self.assertFalse(row["after_clean"]["verified_at_step"])
        self.assertIsNone(row["after_verified"])
        for field, value in (("status", 1), ("ok", False), ("exec_demo", True),
                             ("truncated", True), ("diagnostics", ["traceback"])):
            changed = deepcopy(run["steps"])
            changed[2]["actions"][0][field] = value
            self.assertEqual(list(signals(changed)), [(3, "mixed")])
