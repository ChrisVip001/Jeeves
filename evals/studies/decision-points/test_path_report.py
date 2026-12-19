"""The published samples and the live meter must remain independently checkable offline."""

import copy
import json
import unittest

from edit_controls import before_edit, change, example
from path_report import CASES, DATA, contrasts, controls, load, measure, validate
from receipt_facts import facts


class EditStudy(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.runs = load()

    def test_completed_transmissions_and_unsent_local_stops(self):
        all_runs = measure(self.runs)
        self.assertEqual((all_runs["requests"], all_runs["reused"], all_runs["calls"]), (69, 63, 78))
        self.assertEqual((all_runs["inputs"], all_runs["outputs"], all_runs["cached"]), (738383, 35144, 640128))
        self.assertEqual((all_runs["scope"], all_runs["edits"], all_runs["delivered"]), (1, 0, 0))
        self.assertIsNone(all_runs["tokens_per_delivery"])
        self.assertEqual(all_runs["repeated_commands"], 0)
        self.assertEqual(all_runs["repeated_nonempty_outputs"], 1)

    def test_receipt_belongs_to_next_request_and_final_action_has_no_observation(self):
        for case, expected in (("code-11", (23, 20, 5)), ("code-06", (37, 34, 17))):
            stats = measure([r for r in self.runs if r["case"] == case])
            self.assertEqual((stats["decisions"], stats["confirmed"], stats["neither"]), expected)
        stats = measure(self.runs)
        self.assertEqual((stats["tokens_after_location"], stats["tokens_following_neither"]), (746249, 275198))
        self.assertEqual((stats["production_only"], stats["tests_only"], stats["both"]), (8, 6, 18))
        self.assertEqual((stats["located_input"], stats["located_cache"], stats["located_output"]),
                         (712061, 630016, 34188))
        self.assertEqual((stats["starting_input"], stats["growth_with_matches"], stats["growth_without_matches"]),
                         (288426, 314287, 109348))

    def test_reject_spurious_delivery_resends_and_unpaired_calls(self):
        for key, value in (("delivered", True), ("first_edit", 1), ("receipts", 0), ("inputs", 0)):
            with self.subTest(key=key), self.assertRaises(ValueError):
                validate({**self.runs[0], key: value})
        for section, key, value in (("blocked", "sent", True), ("steps", "status", 401),
                                    ("steps", "reused", True), ("steps", "wire", 192000),
                                    ("steps", "new_anchors", 20), ("steps", "scope", "candidate")):
            row = copy.deepcopy(self.runs[0])
            obj = row[section] if section == "blocked" else row[section][0]
            obj[key] = value
            with self.subTest(key=key), self.assertRaises(ValueError):
                validate(row)

    def test_fixture_success_is_not_live_delivery(self):
        self.assertEqual(controls(), {"code-11": 4, "code-06": 4})
        self.assertFalse(any(r["first_verified"] for r in self.runs))
        with self.assertRaisesRegex(ValueError, "distinct"):
            change("source.py", "a", "a")

    def test_only_example_input_changes(self):
        self.assertEqual(contrasts(), {"ordinary": 0, "contrast": 2})
        for case in CASES:
            ordinary = example(case, False).splitlines()
            alternative = example(case, True).splitlines()
            self.assertEqual(len(ordinary), len(alternative))
            self.assertEqual(sum(a != b for a, b in zip(ordinary, alternative)), 1)

    def test_one_exit_digit_changes_before_the_first_edit(self):
        history = dict(messages=[{}, {}, {"tool_calls": [{"id": "call_public1"}]},
                                 {"content": "exit 0\nsource"}], tools=["bash"])
        records = json.loads((DATA / "examples.json").read_bytes())
        for pair in json.loads((DATA / "pipeline.json").read_bytes()):
            matches = [r for r in records if r["case"] == pair["case"] and r["contrast"]]
            samples = matches[0]["samples"]
            self.assertEqual(pair["stdout"][:3], [samples[k]["sha256"] for k in ("original", "near", "complete")])
            left, right = [json.dumps(before_edit(history, pair["example_output"], n)) for n in (0, 1)]
            self.assertEqual(len(left), len(right))
            self.assertEqual([(a, b) for a, b in zip(left, right) if a != b], [("0", "1")])
        self.assertEqual(len(history["messages"]), 4)
        self.assertEqual(history["messages"][2]["tool_calls"], [{"id": "call_public1"}])

    def test_diagnostics_never_export_user_content(self):
        secret = "private-marker"
        info = facts(f"cat {secret}.txt | head -1", f"{secret}: Operation not permitted", secret)
        self.assertTrue(info["pipeline"] and info["named_target"])
        self.assertEqual(info["diagnostics"], ["sandbox"])
        self.assertEqual(info["programs"], ["cat", "head"])
        self.assertNotIn(secret, json.dumps(info))
