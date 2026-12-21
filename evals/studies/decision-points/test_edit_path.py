"""Deterministic public trial boundaries. No network or model calls."""

import json
from pathlib import Path
import ssl
import tempfile
import time
import unittest
from unittest.mock import Mock

from edit_path import Evidence, Revisions, summarize
from flash_trial import FlashTrial, INPUT, MODEL, OUTPUT, REQUESTS, encode


class TrialTests(unittest.TestCase):
    def setUp(self):
        self.trial = FlashTrial(time.monotonic())
        self.trial.transport = Mock()
        self.body = dict(
            model=MODEL,
            thinking={"type": "enabled"},
            reasoning_effort="medium",
            tools=[{"function": {"name": "bash"}}],
            stream=True,
            messages=[{"role": "assistant", "reasoning_content": "synthetic prior state"}],
        )
        self.usage = dict(prompt_tokens=100, completion_tokens=25, prompt_cache_hit_tokens=80)
        self.trial.transport.post.return_value = encode(dict(model=MODEL, usage=self.usage, choices=[]))

    def submit(self, event):
        return self.trial.complete(self.body, b"credential", b"loopback", event)

    def test_native_payload_and_cumulative_limits(self):
        event = {}
        self.submit(event)
        self.submit({})
        a, b = [json.loads(c.args[0]) for c in self.trial.transport.post.call_args_list]
        expected = dict(self.body)
        del expected["stream"]
        self.assertEqual(a, dict(expected, max_tokens=OUTPUT))
        self.assertEqual(b, dict(expected, max_tokens=OUTPUT - 25))
        self.assertEqual((self.trial.inputs, self.trial.outputs), (200, 50))
        self.assertEqual(event["cached"], 80)
        self.assertNotIn("synthetic", str(event))
        self.assertNotIn("credential", str(event))

    def test_no_automatic_resubmission_after_possible_submission(self):
        self.trial.transport.post.side_effect = ssl.SSLEOFError()
        with self.assertRaises(ssl.SSLEOFError):
            self.submit({})
        with self.assertRaises(RuntimeError):
            self.submit({})
        self.trial.transport.post.assert_called_once()
        self.trial.transport.close.assert_called_once()

    def test_measured_prefix_is_reserved_once_per_request_and_new_data_is_bounded(self):
        self.body["messages"][0]["reasoning_content"] = "a" * 60_000
        self.usage["prompt_tokens"] = 18_112
        self.trial.transport.post.return_value = encode(dict(model=MODEL, usage=self.usage))
        self.submit({})
        self.trial.inputs = 129_586
        self.body["messages"].append(dict(role="tool", content="结果" * 1000))
        event = {}
        self.submit(event)
        self.assertGreater(event["wire"], INPUT - 129_586)
        self.assertGreaterEqual(event["reserved_input"], 18_112 + 6000 + 1024)
        self.assertEqual(self.trial.inputs, 129_586 + 18_112)
        self.body["messages"].append(dict(role="tool", content="b" * 32_000))
        with self.assertRaisesRegex(ValueError, "input_reserve"):
            self.submit({})
        self.assertEqual(self.trial.transport.post.call_count, 2)

    def test_same_size_different_prefix_cannot_reuse_the_input_count(self):
        self.body["messages"][0]["reasoning_content"] = "x" * 3000
        self.submit({})
        self.trial.inputs = INPUT - 2000
        self.body["messages"][0]["reasoning_content"] = "y" * 3000
        with self.assertRaisesRegex(ValueError, "input_reserve"):
            self.submit({})
        self.trial.transport.post.assert_called_once()

    def test_tool_change_invalidates_measured_prefix(self):
        self.body["messages"][0]["reasoning_content"] = "x" * 3000
        self.submit({})
        self.trial.inputs = INPUT - 2000
        self.body["tools"][0]["function"]["description"] = "changed"
        with self.assertRaisesRegex(ValueError, "input_reserve"):
            self.submit({})
        self.trial.transport.post.assert_called_once()

    def test_conflicting_usage_stops_a_trial(self):
        self.usage["prompt_cache_hit_tokens"] = 101
        self.trial.transport.post.return_value = encode(dict(model=MODEL, usage=self.usage, choices=[]))
        with self.assertRaisesRegex(ValueError, "usage"):
            self.submit({})
        self.assertTrue(self.trial.stopped)
        self.assertEqual(self.trial.inputs, 0)

    def test_local_stops_cannot_send(self):
        for key, value in (("attempts", REQUESTS), ("outputs", OUTPUT), ("inputs", INPUT - 512)):
            trial = FlashTrial(time.monotonic())
            trial.transport = Mock()
            setattr(trial, key, value)
            event = {}
            with self.assertRaises(ValueError):
                trial.complete(self.body, b"test-secret", b"local-key", event)
            self.assertFalse(event["sent"])
            trial.transport.post.assert_not_called()
        self.body["messages"] = [{"role": "user", "content": "leaked loopback"}]
        with self.assertRaisesRegex(ValueError, "private"):
            self.submit({})
        self.trial.transport.post.assert_not_called()


class Paths(unittest.TestCase):
    def test_match_only_unique_old_lines_and_confirmed_receipts(self):
        with tempfile.TemporaryDirectory() as d:
            p = Path(d)
            common = "identical boilerplate"
            anchor = "return old_implementation(arg)"
            extra = "return new_implementation(arg)"
            test = "assert behavior_is_valid()"
            (p / "a.py").write_text(f"{common}\n{anchor}\n")
            (p / "b.py").write_text(f"{common}\n{extra}\n")
            (p / "test_a.py").write_text(test)
            ref = f"diff --git a/a.py b/a.py\n@@ -1,2 +1,2 @@\n {common}\n-{anchor}\n+{extra}\n"
            e = Evidence()
            e.observe([dict(role="user", content=anchor)])
            msg = dict(role="tool", content=f"a.py:2: {anchor}\n{test}")
            e.observe([msg, msg])
            e.observe([msg, dict(role="assistant"), msg])
            count, observed = e.measure(p, ["a.py", "b.py"], ["test_a.py"], ref)
            self.assertEqual(count, 1)
            self.assertEqual([t["anchors"] for t in observed], [0, 1, 1])
            self.assertEqual([t["new_source"] for t in observed], [0, 1, 0])
            self.assertEqual([t["new_tests"] for t in observed], [0, 1, 0])
            self.assertEqual(observed[-1]["old_source"], 1)
            self.assertNotIn(anchor, str(observed))

    def test_first_edit_correct_revision_and_delivery_are_distinct(self):
        r = Revisions()
        for n, d in enumerate(["", "incorrect", "incorrect", "correct", "", "incorrect"], 1):
            r.record(n, "candidate" if d else "stale", d)
        r.record(7, "scope", "")
        check = Mock(side_effect=lambda d: dict(official="passed", verified=d == "correct"))
        grades = r.grades(check)
        self.assertEqual(check.call_count, 2)
        self.assertEqual(r.history, [0, 1, 1, 2, 0, 1, 3])
        steps = [
            dict(revision=v, anchors=min(i, 2), input=7, output=3, new_source=0, new_tests=int(i == 2))
            for i, v in enumerate(r.history)
        ]
        summary = summarize(2, steps, grades)
        self.assertEqual((summary["first_related"], summary["located"]), (2, 3))
        self.assertEqual((summary["first_edit"], summary["first_verified"]), (2, 4))
        self.assertEqual((summary["gap"], summary["gap_tokens"]), (1, 10))
        self.assertFalse(summary["final_verified"])
        self.assertEqual(summary["observations"], 1)
        self.assertEqual(summary["no_new_matches"], 1)
        with self.assertRaises(ValueError):
            r.record(9, "candidate", "gap")

    def test_missing_anchor_and_missing_answer_are_not_empty_reads(self):
        blank = [dict(official="stale", verified=False)]
        row = dict(revision=0, anchors=0, input=3, output=1, new_source=0, new_tests=0)
        self.assertIsNone(summarize(0, [row], blank)["located"])
        row["anchors"] = 2
        s = summarize(2, [row], blank)
        self.assertEqual((s["observations"], s["no_new_matches"], s["gap"]), (0, 0, 1))
        self.assertIsNone(s["first_verified"])
        self.assertFalse(summarize(2, [], blank)["final_verified"])
