"""No provider, credentials, third-party code or shell commands."""

from copy import deepcopy
import json
import unittest

from assertion_feedback import ARMS, ORDER, paired, project, script
from assertion_report import DATA, load, report, verify_plan
from post_edit_report import DATA as BASE, describe, validate
from rebuild import history
from report import HERE


class Projection(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.source = "            positions = [1]\n            uuids = [2]\n"
        template = json.loads((HERE / "template.json").read_bytes())
        cls.history = history("code-06", "public issue", cls.source, template)
        cls.example = json.loads((BASE / "protocol.json").read_bytes())["plan"]["fixtures"][0]["output"]
        cls.detail = "test_message_metadata (__main__.Example) ... FAIL\nAssertionError: 2 != 3\n"
        cls.pair = paired("code-06", "partial", cls.history, cls.source, cls.example, cls.detail, "/sample")

    def test_only_early_receipt_changes_even_if_the_model_repeats_the_example(self):
        full = deepcopy(self.pair["assertion"])
        detail = full["messages"][-2]["content"]
        self.assertEqual(detail, "exit 1\n" + self.example + self.detail)
        tail = [dict(role="assistant", reasoning_content="native"),
                dict(role="tool", content=detail + "\n[elapsed 1.9s]")]
        full["messages"].extend(tail)
        for arm in ARMS:
            view = project(full, self.pair, arm)
            self.assertEqual(view["messages"], self.pair[arm]["messages"] + tail)
        self.assertEqual(self.pair["raw"]["messages"][-2]["content"], "exit 1\n" + self.example)
        self.assertEqual(full["messages"][-4]["content"], detail)

    def test_changed_exit_code_and_added_prompt_do_not_reach_the_provider(self):
        with self.assertRaisesRegex(ValueError, "unittest output"):
            paired("code-06", "partial", self.history, self.source, self.example, "ok\n", "/sample")
        wrong = deepcopy(self.pair["assertion"])
        wrong["messages"][-2]["content"] = wrong["messages"][-2]["content"].replace("exit 1", "exit 0")
        with self.assertRaisesRegex(ValueError, "setup"):
            project(wrong, self.pair, "raw")
        changed = deepcopy(self.pair)
        changed["raw"]["messages"][0]["content"] += " altered"
        with self.assertRaisesRegex(ValueError, "different history"):
            project(self.pair["assertion"], changed, "raw")

    def test_each_state_has_one_of_each_view_and_order_is_balanced(self):
        for i in range(0, len(ORDER), 2):
            x, y = ORDER[i:i + 2]
            self.assertEqual(x[:2], y[:2])
            self.assertCountEqual([x[2], y[2]], ARMS)
            self.assertIn("unittest.TextTestRunner", script(x[0]))
        for key in ("code-06", "code-11", "partial", "complete"):
            self.assertCountEqual([a for k, s, a in ORDER[::2] if key in (k, s)], ARMS)


class Archive(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.runs = load()
        cls.plan = json.loads((DATA / "protocol.json").read_bytes())["plan"]

    def test_length_is_billed_but_never_counts_as_an_answer(self):
        run = self.runs[3]
        self.assertEqual(run["stop"], "ValueError")
        self.assertEqual(run["blocked"], dict(step=9, stage="local", sent=False))
        self.assertTrue(run["final_verified"])
        self.assertFalse(run["answered"] or run["delivered"])
        row = describe(run)
        self.assertEqual(row["tokens_by_decision"]["truncated"], 23220 + 5539)
        self.assertNotIn("answer", row["decisions"])
        self.assertEqual(row["tokens"], row["after_first_pass"])

    def test_other_local_errors_and_ambiguous_submissions_still_stop_the_audit(self):
        run, fixture = self.runs[3], self.plan["fixtures"][1]
        validate(dict(run, stop="limit"), fixture)
        for changes in (dict(answered=True), dict(delivered=True), dict(stop="unknown"),
                        dict(blocked=dict(run["blocked"], sent=True)), dict(blocked=None)):
            with self.assertRaises(ValueError):
                validate(dict(run, **changes), fixture)
        for field, value in (("stop", "stop"), ("sent", False), ("status", 401)):
            row = deepcopy(run)
            row["steps"][-1][field] = value
            with self.assertRaises(ValueError):
                validate(row, fixture)
        with self.assertRaises(ValueError):
            validate(dict(self.runs[2], stop="ValueError"), fixture)

    def test_exit_zero_does_not_hide_import_failure(self):
        for key in ("import_error", "module_message", "traceback", "tests"):
            plan = deepcopy(self.plan)
            plan["probes"][1]["checks"]["piped"][key] = 0 if key == "tests" else True
            with self.assertRaisesRegex(ValueError, "failed launch"):
                verify_plan(plan)

    def test_passing_runner_can_leave_the_faulty_seed_untouched(self):
        data = report(self.runs)
        self.assertEqual(data["truncated"], [4, 7])
        self.assertEqual(data["total"]["tokens"], 791663 + 59500)
        for arm in ARMS:
            totals = data["by_group"][arm]
            self.assertEqual((totals["final_verified"], totals["delivered"]), (2, 1))
            self.assertEqual(totals["import_on_runner"], 0)
        self.assertEqual([(r["kept_passing"], r["first_loss"]) for r in data["runs"][4:6]],
                         [(True, None), (False, 12)])
        for run in self.runs[6:]:
            test, = run["steps"][2]["actions"]
            self.assertTrue(test["cd_tests"] and test["known_test"] and test["outcome"] == "passed")
            self.assertTrue(all(s["same_seed"] for s in run["steps"]))
            self.assertFalse(run["final_verified"])
        for name, expected in (("after_verified", (6, 6, 2, 39, 498985)),
                               ("after_clean", (3, 1, 0, 14, 212947)),
                               ("after_any", (5, 3, 1, 18, 290813))):
            window = data["windows"][name]
            self.assertEqual(tuple(window[k] for k in (
                "runs", "verified_at_step", "lost_pass", "requests", "tokens"
            )), expected)
