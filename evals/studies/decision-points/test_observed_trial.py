"""Drive the public observation adapter without executing commands or using a network."""

import json
from pathlib import Path
import ssl
import time
import unittest
from unittest.mock import Mock

from flash_trial import MODEL, OUTPUT, encode
from nodes import NODES
from observed_trial import ObservedTrial


class Observation(unittest.TestCase):
    def setUp(self):
        self.snapshot = Mock(return_value=("candidate", [NODES["code-06"].path], "private patch"))
        self.trial = ObservedTrial("code-06", time.monotonic(), self.snapshot)
        self.post = Mock()
        self.trial.meter.transport.post = self.post
        self.messages = [dict(role="user", content="public task")]
        self.actions = dict(
            role="assistant", reasoning_content="local private reasoning",
            tool_calls=[dict(id=ident, function=dict(name="bash")) for ident in ("a", "b")],
        )
        self.score = Mock(return_value=dict(target=True, required=6, regressions=6, status="exit 0"))
        self.sandbox = Mock(return_value=dict(
            status="exit 0", stdout=json.dumps(dict(locations=True, identifiers=True, separate=True))
        ))

    def submit(self, assistant=None, text="Done", *, stop="stop", tokens=1):
        reply = dict(message=assistant or dict(role="assistant", content=text),
                     finish_reason="tool_calls" if assistant else stop)
        self.post.return_value = encode(dict(model=MODEL, choices=[reply], usage=dict(
            prompt_tokens=10, completion_tokens=tokens, prompt_cache_hit_tokens=0)))
        return self.trial.complete(
            dict(model=MODEL, thinking=dict(type="enabled"), reasoning_effort="medium",
                 tools=[dict(function=dict(name="bash"))], messages=self.messages),
            b"credential", b"loopback",
        )

    def first(self):
        self.submit(self.actions)
        self.messages.extend([self.actions] + [
            dict(role="tool", content="private receipt", tool_call_id=i) for i in ("a", "b")
        ])

    def finish(self, completed=True):
        return self.trial.finish(Path("."), [], [], "", self.score, self.sandbox, completed=completed)

    def test_one_revision_for_two_calls_and_no_grading_before_exit(self):
        self.first()
        self.submit()
        self.score.assert_not_called()
        self.sandbox.assert_not_called()
        result = self.finish()
        self.assertEqual((result["first_edit"], result["first_verified"]), (1, 1))
        self.assertTrue(result["first_edit_verified"])
        self.assertEqual(result["after_first_pass"], dict(replies=1, calls=0, input=10, cached=0, output=1))
        self.assertTrue(result["delivered"])
        self.score.assert_called_once_with("code-06", "private patch")
        self.assertEqual(self.sandbox.call_args.args[:2], ("code-06", "private patch"))
        self.assertNotIn("private", json.dumps(result))
        self.assertNotIn("private patch", self.post.call_args.args[0].decode())
        with self.assertRaises(RuntimeError):
            self.finish()

    def test_missing_or_reordered_receipts_stop_before_submission(self):
        self.first()
        self.messages[-2:] = self.messages[-2:][::-1]
        with self.assertRaisesRegex(ValueError, "history"):
            self.submit()
        with self.assertRaises(RuntimeError):
            self.submit()
        self.post.assert_called_once()
        result = self.finish()
        self.assertFalse(result["blocked"]["sent"])
        self.assertEqual(result["after_first_pass"]["replies"], 0)
        self.assertTrue(result["final_verified"])
        self.assertFalse(result["delivered"])

    def test_no_replay_after_reasoning_was_lost(self):
        self.first()
        del self.messages[1]["reasoning_content"]
        with self.assertRaisesRegex(ValueError, "history"):
            self.submit()
        self.post.assert_called_once()

    def test_empty_final_reply_is_not_delivery(self):
        self.first()
        self.submit(text="  ")
        result = self.finish()
        self.assertTrue(result["final_verified"])
        self.assertFalse(result["delivered"])

    def test_later_revert_counts_even_without_delivery(self):
        self.first()
        self.submit(dict(role="assistant", tool_calls=[dict(id="c", function=dict(name="bash"))]))
        self.snapshot.return_value = "stale", [], ""
        result = self.finish(False)
        self.assertTrue(result["first_edit_verified"])
        self.assertEqual(result["after_first_pass"], dict(replies=1, calls=1, input=10, cached=0, output=1))
        self.assertFalse(result["final_verified"])
        self.assertFalse(result["delivered"])

    def test_exhausted_native_reply_stops_locally_without_replay_or_delivery(self):
        self.first()
        self.submit(text="partial", stop="length", tokens=OUTPUT - 1)
        with self.assertRaisesRegex(ValueError, "^limit$"):
            self.submit()
        with self.assertRaises(RuntimeError):
            self.submit()
        self.assertEqual(self.post.call_count, 2)
        result = self.finish(False)
        self.assertEqual(result["blocked"], dict(step=3, stage="local", sent=False))
        self.assertEqual(result["steps"][-1]["stop"], "length")
        self.assertTrue(result["final_verified"])
        self.assertFalse(result["delivered"])

    def test_loss_on_followup_keeps_first_edit_and_does_not_replay(self):
        self.first()
        self.post.side_effect = ssl.SSLEOFError()
        with self.assertRaises(ssl.SSLEOFError):
            self.submit()
        with self.assertRaises(RuntimeError):
            self.submit()
        self.assertEqual(self.post.call_count, 2)
        result = self.finish(False)
        self.assertEqual(len(result["steps"]), 1)
        self.assertEqual(result["first_verified"], 1)
        self.assertFalse(result["delivered"])

    def test_no_answer_no_delivery_and_no_scoring_out_of_scope(self):
        self.first()
        self.snapshot.return_value = "scope", ["tests/demo.py"], ""
        result = self.finish()
        self.score.assert_not_called()
        self.sandbox.assert_not_called()
        self.assertFalse(result["delivered"])
        self.assertIsNone(result["first_edit"])
        self.assertIsNone(result["first_edit_verified"])
        self.assertIsNone(result["after_first_pass"])
        self.assertEqual(result["steps"][0]["scope"], "scope")
