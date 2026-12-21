"""Exercise the controlled history boundary without a workspace, model or network."""

from copy import deepcopy
import json
import unittest
from unittest.mock import patch

from edit_controls import before_edit
from feedback import CAPTURES, continuation, paired_requests
from feedback_report import controls, describe, load, matched, totals, validate
from flash_trial import encode
from nodes import fingerprint
from report import HERE


class Feedback(unittest.TestCase):
    def setUp(self):
        template = json.loads((HERE / "template.json").read_bytes())
        fixture = dict(tools=template["tools"], messages=[
            dict(role="system", content="fixed"),
            dict(role="user", content="task"),
            dict(role="assistant", content="", reasoning_content="", tool_calls=[
                dict(id="call_public1", type="function", function=dict(name="bash", arguments="{}")),
            ]),
            dict(role="tool", tool_call_id="call_public1",
                 content="exit 0\nfull log: $JEEVES_OUTPUTS/call_public1.log\nsource\n"),
        ])
        case = "code-06"
        sample = dict(CAPTURES[case])
        sample["normalized_prefixes"] = [
            fingerprint(before_edit(fixture, sample["example_output"], i)) for i in (0, 1)
        ]
        with patch.dict(CAPTURES, {case: sample}):
            self.pair = paired_requests(case, fixture, "/public")
            fixture["messages"][1]["content"] += " extra"
            with self.assertRaisesRegex(ValueError, "changed prefix"):
                paired_requests(case, fixture, "/public")

    def test_first_payload_differs_only_at_exit_digit(self):
        a, b = map(encode, self.pair)
        self.assertEqual(len(a), len(b))
        self.assertEqual([(x, y) for x, y in zip(a, b) if x != y], [(ord("0"), ord("1"))])
        self.assertIn("/public/sandbox/work", self.pair[0]["tools"][0]["function"]["description"])

    def test_only_setup_paths_and_timings_are_normalized(self):
        expected = self.pair[1]
        body = deepcopy(expected)
        source, example = body["messages"][3:]
        source["content"] = "exit 0\nfull log: /local/outputs/cmd-abc.log\nsource\n"
        example["content"] += "\n[elapsed 1.4s]"
        tail = [dict(role="assistant", reasoning_content="native state"),
                dict(role="tool", content="exit 0\nfull log: /local/cmd-X.log\n[elapsed 9.0s]")]
        body["messages"].extend(tail)
        original = deepcopy(body)
        self.assertEqual(continuation(body, expected)["messages"], expected["messages"] + tail)
        self.assertEqual(body, original)
        source["content"] = source["content"].replace("/local/outputs", "$JEEVES_OUTPUTS")
        self.assertEqual(continuation(body, expected)["messages"], expected["messages"] + tail)

    def test_rejects_mismatched_request_before_forwarding(self):
        expected = self.pair[1]
        for index in (0, 1, 3, 4):
            body = deepcopy(expected)
            body["messages"][index]["content"] += " altered"
            with self.assertRaisesRegex(ValueError, "observation"):
                continuation(body, expected)
        for key, value in (("tools", []), ("model", "other"), ("reasoning_effort", "low"),
                           ("thinking", {"type": "disabled"}), ("messages", expected["messages"][:4])):
            with self.assertRaises(ValueError):
                continuation(dict(expected, **{key: value}), expected)
        with self.assertRaises(ValueError):
            continuation(self.pair[0], expected)


class RecordedContinuations(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.runs = load()

    def test_scoring_keeps_unanswered_correct_patch_and_censoring_separate(self):
        zero, one = self.runs[:2]
        self.assertEqual(describe(zero)["first_verified"], 8)
        self.assertTrue(zero["final_verified"])
        self.assertFalse(zero["delivered"])
        self.assertIsNone(describe(one)["first_edit"])
        self.assertIsNone(totals([zero, one])["tokens_per_delivery"])
        common = matched([zero, one])
        self.assertEqual([m["decisions"] for m in common.values()], [7, 7])
        self.assertFalse(any(m["edited"] for m in common.values()))
        self.assertEqual(common, matched([one, zero]))
        with self.assertRaisesRegex(ValueError, "wrong pair"):
            matched([zero, self.runs[2]])

    def test_post_edit_trajectory_preserves_revert_and_restoration(self):
        run = self.runs[2]
        self.assertIsNone(describe(run)["first_regression"])
        self.assertEqual([s["revision"] for s in run["steps"]][6:], [1, 1, 1, 1, 1, 0, 1, 1])
        self.assertEqual(describe(run)["post_edit_tokens"], 55451)
        self.assertTrue(run["delivered"])
        changed = deepcopy(run)
        changed["grades"][1]["checks"]["identifiers"] = False
        with self.assertRaisesRegex(ValueError, "incorrect grade"):
            validate(changed)

    def test_early_success_can_regress_while_the_original_suite_stays_green(self):
        run = self.runs[3]
        self.assertEqual(run["first_edit"], run["first_verified"])
        self.assertEqual(run["first_verified"], 2)
        self.assertEqual(describe(run)["first_regression"], 5)
        self.assertEqual([s["revision"] for s in run["steps"]], [0, 1, 1, 1, 2, 2, 2, 2, 3, 2, 2])
        self.assertTrue(all(g["official"] == "passed" for g in run["grades"][1:]))
        self.assertFalse(run["grades"][2]["checks"]["identifiers"])
        self.assertFalse(run["final_verified"] or run["delivered"])
        self.assertEqual(run["terminal"], "completed")
        self.assertEqual(totals(self.runs)["tokens_per_delivery"], 373748)

    def test_separate_receipts_keep_the_four_failed_checks_visible(self):
        self.assertEqual(controls(), {"snapshots": 8, "hidden": 4})
        changed = deepcopy(self.runs[0])
        changed["steps"][0]["actions"][0]["status"] = 1
        with self.assertRaisesRegex(ValueError, "receipt status"):
            validate(changed)

    def test_cannot_turn_a_local_stop_into_a_reply_or_a_delivery(self):
        for key, value in (("delivered", True), ("requests", 9), ("receipts", 10),
                           ("first_observation", [0, 1]), ("first_verified", None)):
            with self.subTest(key=key), self.assertRaises(ValueError):
                validate(dict(self.runs[0], **{key: value}))
        changed = deepcopy(self.runs[0])
        changed["blocked"]["sent"] = True
        with self.assertRaisesRegex(ValueError, "ambiguous"):
            validate(changed)
