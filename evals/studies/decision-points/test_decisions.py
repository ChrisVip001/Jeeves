"""No model or shell. Exercise the redaction, controls and accounting boundaries."""

import copy
import json
from pathlib import Path
import tempfile
import unittest

from nodes import ARMS, NODES, condition, fingerprint, schedule
from rebuild import history, request_digest
from report import HERE, calibration, decompose, group, measure, phases, proposals, rows, study
from signals import Signals, outcome, proposal
from view_checks import check


class Decisions(unittest.TestCase):
    def test_exit_is_not_a_verdict(self):
        for body, ok, result in (
            ("3 passed, 1 failed", True, ("failed", 0)),
            ("ERROR: file or directory not found: tests", True, ("startup", 0)),
            ("no tests ran", True, ("startup", 0)),
            ("2 passed", False, ("nonzero", 0)),
            ("2 passed\n4 passed", True, ("unknown", 0)),
            ("Ran 64 tests in 1s\n\nOK", True, ("passed", 64)),
        ):
            self.assertEqual(outcome(body, ok), result)
        self.assertEqual(proposal("python -m pytest -q"), "test")
        self.assertEqual(proposal("p.write_text('abc')"), "write")

    def test_private_strings_not_exported_or_counted_before_observation(self):
        with tempfile.TemporaryDirectory() as d:
            file = Path(d) / "test_case.py"
            marker = "this_string_must_stay_local"
            file.write_text(marker)
            signals = Signals(Path(d), [file.name])
            for i in ("a", "b"):
                signals.begin(i, "cat " + marker)
                signals.end(i, marker, True)
            self.assertIsNone(signals.rows[0]["new_tests"])
            parts = [dict(role="tool", tool_call_id=k, content=marker) for k in ("a", "b")]
            signals.observe(parts)
            self.assertEqual([r["new_tests"] for r in signals.rows], [1, 0])
            self.assertEqual(signals.rows[0]["cmd_id"], signals.rows[1]["cmd_id"])
            self.assertNotIn(marker, json.dumps(signals.rows))
            with self.assertRaises(ValueError):
                signals.observe(parts)

    def test_only_last_observation_changes(self):
        case = "code-06"
        m = [dict(role="system", content="system"), dict(role="user", content="public")]
        for i, cmd in enumerate(NODES[case].commands):
            call = dict(id=str(i), function=dict(name="bash", arguments=json.dumps(dict(command=cmd))))
            m.append(dict(role="assistant", tool_calls=[call]))
            m.append(dict(role="tool", tool_call_id=str(i), content="exit 0\nresult\n"))
        data = dict(messages=m, tools=[dict(function=dict(name="bash"))])
        orig = copy.deepcopy(data)
        full, status, sol = [condition(case, data, arm) for arm in ARMS]
        self.assertEqual(orig, data)
        self.assertEqual(fingerprint(full), fingerprint(sol))
        self.assertNotEqual(status, full)
        self.assertEqual(status["messages"][-1]["content"], "exit 0\n")
        status["messages"][-1]["content"] = m[-1]["content"]
        self.assertEqual(full, status)
        for key, value in (("content", "exit 0\nWarning: noise\n"), ("tool_call_id", "mismatch")):
            changed = copy.deepcopy(orig)
            changed["messages"][-1][key] = value
            with self.assertRaises(ValueError):
                condition(case, changed, ARMS[0])
        data["tools"] *= 2
        with self.assertRaises(ValueError):
            condition(case, data, ARMS[0])

    def test_each_arm_runs_once_per_position(self):
        for case in NODES:
            arms = [arm for k, rep, arm in schedule() if k == case]
            self.assertEqual(len(arms), 9)
            for position in range(3):
                self.assertCountEqual(arms[position::3], ARMS)

    def test_post_change_cost_is_allocated_once(self):
        steps, calls = [], []

        def add(cmd, result, checks=0, changed=0):
            i = str(len(steps) + 1)
            steps.append(dict(step=i, input="90", output="10", changed=str(changed)))
            if cmd:
                calls.append(
                    dict(
                        step=i,
                        runner="0" if result == "ok" else "1",
                        cmd_id=str(cmd),
                        output_id=str(cmd),
                        result=result,
                        exit="ok",
                        checks=str(checks),
                    )
                )

        add(1, "startup")
        add(2, "failed")
        add(2, "failed")
        add(3, "ok", changed=1)
        add(2, "failed")
        add(4, "passed", 2)
        add(5, "passed", 4)
        add(6, "passed", 5, changed=1)
        add(None, None)
        calls.append(dict(calls[0], cmd_id="15", runner="0", result="ok"))
        result = phases(steps, calls)
        self.assertEqual(sum(row["tokens"] for row in result.values()), 900)
        self.assertEqual(result["first_check"]["requests"], 2)
        for key in (
            "runner_startup",
            "edit_after_failure",
            "same_command_and_result",
            "more_checks",
            "check_after_failure",
            "mixed",
            "answer",
        ):
            self.assertEqual(result[key], dict(requests=1, tokens=100))

    def test_archive_detects_pairing_usage_and_delivery_errors(self):
        for k in ("code-06", "code-14"):
            key = ("repeat", k)
            (run,) = group(rows("runs"))[key]
            steps = group(rows("steps"))[key]
            calls = group(rows("calls"))[key]
            controls = next(t["controls"] for t in rows("tasks") if t["case"] == k)
            summary = measure(run, steps, calls, controls)
            self.assertEqual((summary["passed"], summary["delivered"]), (1, 0))
            for item, field, value in (
                (run, "delivered", "1"),
                (steps[-1], "input", "0"),
                (calls[-1], "observed", "1"),
                (calls[0], "result", "unconfirmed"),
                (calls[0], "ordinal", "2"),
                (steps[1], "step", "3"),
                (steps[1], "prefix", "0"),
                (steps[1], "paired", "0"),
                (steps[1], "folds", "1"),
            ):
                old = item[field]
                item[field] = value
                with self.assertRaises(ValueError):
                    measure(run, steps, calls, controls)
                item[field] = old

    def test_probes_are_paired_only_on_valid_replies(self):
        lock = json.loads((HERE / "study.json").read_bytes())
        data = rows("probes")

        def run(d):
            return proposals(d, lock)

        with self.assertRaises(ValueError):
            run(data[:-1])
        for field, value in (("context", "x" * 64), ("wire_sha256", "d" * 64), ("input", "50000")):
            changed = copy.deepcopy(data)
            changed[0][field] = value
            with self.assertRaises(ValueError):
                run(changed)
        for i, row in enumerate(data):
            if row["arm"] == "flash_full" and row["status"] == "ok" and row["phase"] == "before":
                peers = [r for r in data if r["case"] == row["case"] and r["rep"] == row["rep"]]
                if all(
                    r["status"] == "ok" and r["intent"] not in ("invalid", "incomplete")
                    for r in peers
                    if r["arm"] != "sol_full"
                ):
                    break
        else:
            self.fail("no paired before-edit replies")
        changed = copy.deepcopy(data)
        changed[i].update(
            status="SSLEOFError",
            input="",
            output="",
            cached="",
            intent="",
            proposed="",
            focus_write="",
            mentions_path="",
        )

        def n(records):
            return run(records)["paired_vs_flash_full"]["flash_status"]["before"]["pairs"]

        self.assertEqual(n(changed), n(data) - 1)
        changed[i]["status"] = "provider_403"
        with self.assertRaises(ValueError):
            run(changed)

    def test_protocol_and_timing(self):
        lock = json.loads((HERE / "study.json").read_bytes())
        data = rows("probes")
        self.assertEqual(sum(int(r["sent"]) for r in data), 26)
        self.assertEqual([r["ordinal"] for r in data if r["status"] == "provider_429"], ["3", "5"])
        for change in ({"start_ms": "65000"}, {"order": "2"}):
            broken = copy.deepcopy(data)
            broken[4].update(change)
            with self.assertRaises(ValueError):
                proposals(broken, lock)

    def test_reconstruction_uses_only_the_scripted_ranges(self):
        template = json.loads((HERE / "template.json").read_bytes())
        src = "".join(f"line {i}\n" for i in range(1, 400))
        for k in NODES:
            view = history(k, "public\r\nissue\n", src, template)
            self.assertEqual("public\r\nissue", view["messages"][1]["content"])
            self.assertEqual(len({request_digest(a, condition(k, view, a)) for a in ARMS}), 3)
        receipt = history("code-12", "public", src, template)["messages"][3]["content"].splitlines()
        self.assertIn("line 238", receipt)
        self.assertNotIn("line 239", receipt)
        self.assertIn("line 280", receipt)

    def test_scenarios_need_behavior_and_independent_acceptance(self):
        items = rows("calibration")
        tasks = {r["case"]: r for r in rows("tasks")}
        self.assertEqual(calibration(items, tasks), 10)
        for field, value in (("example_sha256", "0" * 64), ("target", "0"), ("controls", "0")):
            broken = copy.deepcopy(items)
            broken[-1][field] = value
            with self.assertRaises(ValueError):
                calibration(broken, tasks)

    def test_backing_object_is_not_a_slice(self):
        self.assertEqual(check(bytes), dict(middle=True, stride=True, empty=True))
        self.assertEqual(check(lambda v: v.obj), dict(middle=False, stride=False, empty=False))
        plain = memoryview(b"abc")
        self.assertEqual(plain.obj, bytes(plain))

    def test_frozen_results(self):
        d = study()
        self.assertEqual(
            (d["live"]["passed"], d["live"]["delivered"], d["live"]["interrupted"]), (5, 2, 4)
        )
        self.assertEqual(d["live"]["tokens"], 718025)
        self.assertEqual(d["continuity"]["acknowledged_followups"], 85)
        self.assertEqual(d["continuity"]["conflicting_results"], 6)
        self.assertEqual(d["continuity"]["distinct_commands"], d["live"]["commands"])
        self.assertEqual(
            d["probes"]["phase_tokens"]["after"],
            dict(flash_full=12521, flash_status=11908, sol_full=None),
        )
        self.assertEqual(d["same_build"]["cases"], ["code-11", "code-06", "code-12"])
        self.assertEqual(sum(d["post_delta"].values()), 81774)
        self.assertEqual(
            d["probes"]["paired_vs_flash_full"]["flash_status"]["after"],
            dict(pairs=6, neither=2, right=4),
        )
        self.assertEqual(d["probes"]["paired_vs_flash_full"]["sol_full"]["before"], dict(pairs=0))
        self.assertEqual(d["usage"]["input"]["including_reserve"], 1481226)
        self.assertEqual(d["usage"]["output"]["reported"], 38705)
        with self.assertRaises(ValueError):
            decompose([], [{}])
