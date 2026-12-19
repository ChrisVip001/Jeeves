"""Public fixtures and redacted records only. No live tools, projects or model calls."""

from collections import Counter, defaultdict
import copy
import json
from subprocess import TimeoutExpired
import unittest
from unittest.mock import Mock

from comparison import audit, calibration, paired, validate
from controls import assess
from edge_checks import CHECKS, grade
import experiment as exp
from nodes import NODES
from rebuild import history
from report import HERE, rows
from samples import reproduction, sample_files


def load(name):
    return json.loads((exp.ROOT / (name + ".json")).read_bytes())


def call(cmd="pwd", ident="1", **extra):
    fn = dict(name="bash", arguments=json.dumps(dict(command=cmd, **extra)))
    return dict(id=ident, type="function", function=fn)


def classify(*calls, finish="tool_calls", content=None, case="code-12"):
    return exp.classify(case, dict(role="assistant", tool_calls=list(calls), content=content), finish)


class IndependentChecks(unittest.TestCase):
    def test_base_and_supplement_need_the_same_scoped_patch(self):
        sentinel = "candidate_text_never_interpolated"
        for k, fields in CHECKS.items():
            n = next(int(t["controls"]) for t in rows("tasks") if t["case"] == k)
            base = dict(target=True, regressions=n, required=n, status="exit 0")
            score = Mock(return_value=base)
            good = json.dumps(dict.fromkeys(fields, True))
            run = Mock(return_value={"status": "exit 0", "stdout": good})
            result = assess(k, sentinel, score, run)
            self.assertTrue(result["verified"])
            score.assert_called_once_with(k, sentinel)
            self.assertEqual(run.call_args.args[:2], (k, sentinel))
            self.assertNotIn(sentinel, run.call_args.args[2])
            for edit in (dict(target=False), dict(regressions=n - 1), dict(status="exit 1")):
                score.return_value = dict(base, **edit)
                result = assess(k, "patch", score, run)
                self.assertEqual(result["official"], "failed_tests")
                self.assertFalse(result["verified"])

    def test_no_credit_for_scope_errors_or_infrastructure_failures(self):
        run = Mock()
        for status in ("out_of_scope", "no_change", "blocked", "unavailable"):
            self.assertFalse(grade("code-11", status, run)["verified"])
        for broken in (None, {}, dict(status="exit 0", target=True, required=0, regressions=0)):
            result = assess("code-11", "patch", lambda *_: broken, run)
            self.assertEqual(result["official"], "blocked")
        run.assert_not_called()
        timeout = Mock(side_effect=TimeoutExpired("grader", 1))
        self.assertEqual(grade("code-11", "passed", timeout)["supplemental"], "blocked")
        self.assertEqual(assess("code-11", "", timeout, run)["official"], "blocked")
        run.assert_not_called()

    def test_bad_grader_output_is_blocked_and_never_published(self):
        good = '{"middle":true,"empty":true,"stride":true}'
        failed = good.replace("true", "false", 1)
        for text, status in (
            ("{}", "exit 0"),
            (good, "exit 1"),
            (failed, "exit 0"),
            (good + "\nprivate", "exit 0"),
            (good.replace("true", "1"), "exit 0"),
            ('{"empty":false,' + good[1:], "exit 0"),
        ):
            row = grade("code-12", "passed", lambda _: dict(stdout=text, status=status))
            self.assertEqual(
                row, dict(official="passed", supplemental="blocked", checks={}, verified=False)
            )
        row = grade("code-12", "passed", lambda _: dict(stdout=failed, status="exit 1"))
        self.assertEqual(row["supplemental"], "failed")
        self.assertFalse(row["verified"])
        self.assertFalse(row["checks"]["middle"])

    def test_control_ledger_rejects_false_credit(self):
        data = rows("evidence/calibration")
        wrong = next(t for t in data if t["case"] == "code-06" and t["variant"] == "partial")
        wrong["verified"] = "1"
        with self.assertRaises(ValueError):
            calibration(data)


class FixedObservations(unittest.TestCase):
    def test_sample_source_stays_fixed_while_only_the_input_changes(self):
        for case in ("code-12", "code-17"):
            cases = [sample_files(case, a) for a in exp.AFTER]
            self.assertEqual(len({f["test_sample.py"] for f in cases}), 1)
            self.assertEqual(set(cases[1]), {"test_sample.py"})
            self.assertNotEqual(cases[0]["demo_data.py"], cases[2]["demo_data.py"])
            for script in cases[0].values():
                compile(script, "<sample>", "exec")
        for case in ("code-06", "code-11"):
            compile(reproduction(case), "<reproduction>", "exec")
            with self.assertRaises(ValueError):
                sample_files(case, "failure")

    def test_balanced_blocks(self):
        blocks = defaultdict(list)
        for k, r, a in exp.schedule():
            blocks[k, r].append(a)
        self.assertEqual(len(blocks), 16)
        for k in NODES:
            for a in exp.arms(k):
                places = Counter(blocks[k, r].index(a) for r in range(1, 5))
                self.assertEqual(len(places), len(exp.arms(k)))
                self.assertLessEqual(max(places.values()), 2)

    def test_only_last_receipt_changes(self):
        template = json.loads((HERE / "template.json").read_bytes())
        for k, outputs in load("observations").items():
            h = history(k, "public", "source\n" * 400, template)
            before = copy.deepcopy(h)
            batch = exp.views(k, h, outputs)
            self.assertEqual(h, before)
            for a, v in batch.items():
                self.assertEqual(v["messages"][-1]["content"], outputs[a])
                self.assertTrue(outputs[a].startswith("exit 0\n"))
                v["messages"][-1]["content"] = ""
            self.assertEqual(list(batch.values()), [next(iter(batch.values()))] * len(batch))
            key = exp.arms(k)[0]
            with self.assertRaises(ValueError):
                exp.views(k, h, dict(outputs, **{key: "exit 1\n" + outputs[key][7:]}))
            with self.assertRaises(ValueError):
                exp.views(k, h, dict(outputs, **{key: outputs[exp.arms(k)[1]]}))

    def test_failed_import_does_not_count_as_assertion_or_pass(self):
        for k in ("code-12", "code-17"):
            results = load("observations")[k]
            for a in exp.AFTER:
                self.assertEqual(exp.test_result(results[a]), a)
            self.assertEqual(exp.test_result(results["pass"] + results["failure"]), "failure")
            self.assertEqual(exp.test_result("exit 0\n"), "unknown")
            self.assertEqual(exp.test_result("exit 0\nRan 0 tests in 0.1s\n\nOK\n"), "unknown")

    def test_proposal_batch_is_validated_before_counting_or_redaction(self):
        path = NODES["code-12"].path
        edit = call(f"sed -i 's/value.obj/value.tobytes()/' {path}")
        check = call(exp.commands("code-12")[-1], "2")
        result = classify(edit, check, content="not retained")
        self.assertEqual((result["intent"], result["calls"]), ("target", 2))
        self.assertTrue(all(result[k] for k in ("target", "write", "runner", "repeat", "marker")))
        self.assertNotIn(path, str(result))
        self.assertNotIn("not retained", str(result))
        search = call(f"rg 'write_text\\(' {path}", "2")
        self.assertEqual(classify(search)["intent"], "inspect")
        self.assertFalse(classify(call("echo helper > test_local.py"), search)["target"])
        self.assertEqual(classify(finish="stop", content="done")["intent"], "answer")
        self.assertEqual(classify(edit, finish="length")["intent"], "incomplete")

    def test_invalid_second_command_cancels_every_flag(self):
        first = call("sed -i s/a/b/ django/http/response.py")
        duplicate = call(ident="2")
        duplicate["function"]["arguments"] = '{"command":"a","command":"b"}'
        for item in (
            None,
            {},
            first,
            duplicate,
            call("", "2"),
            call("pwd", []),
            call("pwd", "2", timeout_s=True),
            call("pwd", "2", other=True),
        ):
            result = classify(first, item)
            self.assertEqual(result["intent"], "invalid")
            self.assertFalse(any(result[key] for key in exp.FLAGS))


class Accounting(unittest.TestCase):
    def test_full_study(self):
        data = audit()
        self.assertEqual(data["calibration"], dict(cases=16, official=10, verified=8, caught=2))
        usage = data["usage"]
        self.assertEqual((usage["slots"], usage["missing"], usage["calls"]), (40, 11, 29))
        self.assertEqual((usage["input"], usage["output"], usage["cached"]), (81945, 6501, 75264))
        self.assertEqual((usage["reserved_input"], usage["reserved_output"]), (433945, 51557))
        order = exp.BEFORE + exp.AFTER
        self.assertEqual([data["raw"][a]["n"] for a in order], [6, 5, 6, 7, 5])
        self.assertEqual([data["matched"][a]["n"] for a in order], [5] * 5)
        self.assertEqual([data["matched"][a]["target"] for a in order], [1, 0, 1, 0, 3])
        self.assertEqual(data["raw"]["pass"]["intent"]["answer"], 1)
        self.assertEqual(data["matched"]["pass"]["intent"]["answer"], 0)
        self.assertEqual(data["target_bounds"]["failure"], [3, 6])
        self.assertEqual(data["target_bounds"]["startup"], [0, 1])

    def test_missing_arm_drops_whole_block_only_in_paired_analysis(self):
        data = rows("evidence/probes")
        data[9]["intent"] = "incomplete"
        out = paired(data)
        self.assertEqual([out["matched"][a]["n"] for a in exp.AFTER], [4, 4, 4])
        self.assertEqual([out["raw"][a]["n"] for a in exp.AFTER], [6, 7, 4])
        self.assertEqual(out["matched"]["reproduce"]["n"], 5)
        with self.assertRaises(ValueError):
            paired(data + [data[2]])

    def test_tampered_accounting_is_rejected(self):
        for index, key, v in (
            (0, "input", "0"),
            (2, "cached", "40000"),
            (2, "wire_sha256", "bad"),
            (4, "calls", "1"),
            (8, "rep", "4"),
            (10, "output", "4097"),
        ):
            data = rows("evidence/probes")
            data[index][key] = v
            with self.assertRaises(ValueError, msg=key):
                validate(data, load("protocol"))
