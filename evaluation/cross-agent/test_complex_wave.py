"""Adversarial calibration of the new dispatch, research and multi-turn handover cases."""

import json
import sys
import unittest
from pathlib import Path

from check_research import check_claim, normalized
from revised_handover import grade_reply, read_checks

TASKS = Path(__file__).resolve().parent / "tasks"
sys.path.insert(0, str(TASKS / "dispatch-replan"))
from check_dispatch import cases, check_handover, grade_plan  # noqa: E402


class ComplexCases(unittest.TestCase):
    def setUp(self):
        self.base = json.loads((TASKS / "dispatch-replan/files/manifest.json").read_text())

    def test_feasible_greedy_loses_to_global_allocation(self):
        greedy = {"assignments": {"A": "N", "B": None, "C": "P", "D": "V", "E": "Q", "F": None},
                  "points": 30, "cost": 13}
        with self.assertRaisesRegex(ValueError, "feasible but suboptimal"):
            grade_plan(self.base, greedy)

    def test_equal_optima_and_expensive_tie(self):
        alt = dict(cases(self.base))["new ID and tied cheapest slots"]
        for slot in ("TWIN", "V"):
            grade_plan(alt, {"assignments": {"ALT": slot}, "points": 19, "cost": 1})
        with self.assertRaisesRegex(ValueError, "suboptimal"):
            grade_plan(alt, {"assignments": {"ALT": "N"}, "points": 19, "cost": 6})

    def test_fee_is_per_shipment(self):
        alt = dict(cases(self.base))["earlier amendment boundary"]
        plan = {"assignments": {"A": None, "B": "N", "C": "P", "D": "V", "E": "Q", "F": "P"},
                "points": 37, "cost": 17}
        grade_plan(alt, plan)
        with self.assertRaisesRegex(ValueError, "totals differ"):
            grade_plan(alt, dict(plan, cost=13))

    def test_stale_handover_rejected_even_when_totals_match(self):
        note = (TASKS / "dispatch-replan/solution/handover.md").read_text()
        plan = {"assignments": {"A": None, "B": "N", "C": "P", "D": "V", "E": "Q", "F": None},
                "points": 33, "cost": 13}
        with self.assertRaisesRegex(ValueError, "rows disagree"):
            check_handover(note.replace("| B | N |", "| B | HOLD |"), plan, self.base)

    def test_handover_scores_the_shipment_table_independently_of_appendices(self):
        note = (TASKS / "dispatch-replan/solution/handover.md").read_text()
        plan = {"assignments": {"A": None, "B": "N", "C": "P", "D": "V", "E": "Q", "F": None},
                "points": 33, "cost": 13}
        appendix = "| Slot | Capacity |\n| --- | --- |\n| P | 3 |\n"
        for text in (appendix + "\n" + note, note + "\n" + appendix):
            with self.subTest(text=text):
                check_handover(text, plan, self.base)
                with self.assertRaisesRegex(ValueError, "wrong effective change"):
                    check_handover(text.replace("Effective: P ", "Effective: "), plan, self.base)
        for replacement in ("", "| B | N |\n| B | N |", "| B | HOLD |",
                            "| B | N |\n\nSeparate table\n\n| Shipment | Slot |\n| --- | --- |"):
            with self.subTest(replacement=replacement), self.assertRaisesRegex(ValueError, "rows disagree"):
                check_handover(note.replace("| B | N |", replacement) + "\n" + appendix, plan, self.base)
        contradictory = note.split("Points:", 1)[0].replace("| B | N |", "| B | HOLD |")
        with self.assertRaisesRegex(ValueError, "rows disagree"):
            check_handover(note + "\n" + contradictory, plan, self.base)

    def test_duplicate_receipt_and_missing_correction(self):
        task = TASKS / "research-transfer-cutoff"
        sources = {f"sources/{p.name}": normalized(p.read_text()) for p in (task / "files/sources").iterdir()}
        counted = json.loads((task / "solution/findings.json").read_text())["counted_cases"]
        for bad in (dict(counted, value=51), dict(counted, evidence=counted["evidence"][:-1])):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                check_claim("counted_cases", bad, counted, sources)

    def test_revision_format_and_receipts_grade_independently(self):
        current = {"task_id": "task-2", "schedule": "quay-east", "cron": "40 18 29 2 *",
                   "seal": "SEAL-84", "desk": "南台"}
        self.assertTrue(grade_reply(json.dumps(current), current)[1])
        fields, strict = grade_reply(json.dumps(dict(current, desk="北门")), current)
        self.assertFalse(fields["desk"])
        self.assertFalse(strict)
        fields, strict = grade_reply("```json\n" + json.dumps(current) + "\n```", current)
        self.assertTrue(all(fields.values()))
        self.assertFalse(strict)
        self.assertFalse(any(read_checks([], current).values()))


if __name__ == "__main__":
    unittest.main()
