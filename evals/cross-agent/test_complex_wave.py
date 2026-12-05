"""Adversarial calibration of the new dispatch, research and multi-turn handover cases."""

import json
import sys
import unittest
from pathlib import Path

from check_research import check_claim, normalized
from adapters import RunResult
from handover_baseline import audit_run, score, usage_cost
from revised_handover import PROMPTS, grade_reply, read_checks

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

    def test_only_seal_proof_carries_across_the_revision(self):
        goal = dict(task_id="id-east", schedule="quay-east", cron="40 18 29 2 *", seal="SABLE", desk="南台")
        sources = [("t", "task", "id-east 交接"), ("s", "list_schedules", "quay-east 40 18 29 2 *")]
        proof = []
        for ident, name, content in sources:
            proof.extend([{"role": "assistant", "tool_calls": [
                {"id": ident, "function": {"name": name, "arguments": "{}"}}]},
                {"role": "tool", "tool_call_id": ident, "content": content}])
        messages = [{"role": "user", "content": PROMPTS[0]}, *proof, {"role": "user", "content": PROMPTS[1]}]
        rows = [{"request": {"messages": messages}, "sequence": 1}]
        run = RunResult(reply=json.dumps(goal))
        old = score(run, rows, goal, True, [], 1)
        self.assertEqual(old["issues"], ["missing_read:task_record_read", "missing_read:schedule_record_read"])
        messages.extend(proof)
        self.assertTrue(score(run, rows, goal, True, [], 1)["passed"])
        self.assertEqual(score(run, rows, goal, False, [], 1)["issues"], ["missing_read:procedure_read"])
        self.assertFalse(score(run, rows, goal, True, ["outbox"], 1)["passed"])

    def test_post_evidence_calls_count_parallel_calls_and_later_rechecks(self):
        goal = dict(task_id="t1", schedule="s1", cron="q1", seal="v1", desk="d1")
        messages = [{"role": "user", "content": PROMPTS[1]}]
        rows = []
        batches = [[("task", "交接 t1"), ("list_schedules", "s1 q1")],
                   [("grep", "none"), ("glob", "none")], [("read_page", "v1")], []]
        for seq, batch in enumerate(batches, 1):
            calls = [{"name": name, "arguments": "{}"} for name, _ in batch]
            rows.append(dict(phase=1, sequence=seq, request=dict(messages=list(messages)), reply=dict(tool_calls=calls)))
            for j, (name, content) in enumerate(batch):
                ident = f"{seq}-{j}"
                messages.append({"role": "assistant", "tool_calls": [{"id": ident, "function": calls[j]}]})
                messages.append({"role": "tool", "tool_call_id": ident, "content": content})
        stage = score(RunResult(reply=json.dumps(goal)), rows, goal, True, [], 1)
        result = dict(condition="gold", expected=[{}, goal], stages=[stage])
        audit = audit_run(Path("gold"), result, rows)
        self.assertEqual(audit["post_evidence_calls"], ["grep", "glob", "read_page"])
        self.assertEqual(audit["first_other_tool_after_required_evidence"]["request"], 2)

    def test_cost_uses_hit_miss_and_output_without_double_counting_reasoning(self):
        usage = dict(prompt_cache_hit_tokens=60, prompt_cache_miss_tokens=40, prompt_tokens=100,
                     completion_tokens=20, completion_tokens_details={"reasoning_tokens": 15})
        tokens, usd = usage_cost([{"reply": {"usage": usage}}], [1, 10, 100])
        self.assertEqual(tokens, dict(hit=60, miss=40, output=20))
        self.assertAlmostEqual(usd, 2460 / 1_000_000)


if __name__ == "__main__":
    unittest.main()
