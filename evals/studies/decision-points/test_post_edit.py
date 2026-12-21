"""No network or command execution. Exercise the pair contract and post-edit accounting."""

from copy import deepcopy
import json
import unittest

from post_edit import ORDER, check_pair, continuation, request_pair
from post_edit_report import DATA, classify, describe, load, totals, validate
from report import rows


class Grouping(unittest.TestCase):
    def setUp(self):
        source = "            positions = [1]\n            uuids = [2]\n"
        self.output = "locations [('guide.rst', 2), ('guide.rst', 6)] uuids ['a', 'b']\n"
        history = dict(
            messages=[
                dict(role="system", content="unchanged"),
                dict(role="user", content="public issue"),
                dict(role="assistant", content="", reasoning_content="", tool_calls=[
                    dict(id="call_public1", type="function", function=dict(name="bash", arguments="{}")),
                ]),
                dict(role="tool", tool_call_id="call_public1",
                     content="exit 0\nfull log: $JEEVES_OUTPUTS/call_public1.log\nsource\n"),
            ],
            tools=[dict(function=dict(name="bash", description="Run bash in /tmp/public-node/sandbox/work"))],
        )
        self.pair = request_pair("code-06", "partial", history, source, self.output, "/sample")

    def test_only_grouping_changes_and_the_demo_body_is_identical(self):
        left = self.pair["compound"]["messages"]
        right = self.pair["separate"]["messages"]
        self.assertEqual(left[-1]["content"], "exit 0\n" + self.output)
        self.assertEqual([r["content"] for r in right[-2:]], ["exit 1\n" + self.output, "exit 0\n"])
        self.assertEqual([len(p[2]["tool_calls"]) for p in (left, right)], [3, 4])
        for key in ("code-06", "code-11", "partial", "complete"):
            self.assertCountEqual([arm for case, seed, arm in ORDER[::2] if key in (case, seed)],
                                  ["compound", "separate"])

    def test_rejects_changed_prompt_patch_status_or_delimiter(self):
        for index in range(6):
            pair = deepcopy(self.pair)
            pair["compound"]["messages"][index]["content"] += "changed"
            with self.assertRaises(ValueError):
                check_pair(pair, False)
        pair = deepcopy(self.pair)
        pair["separate"]["messages"][2]["tool_calls"][-1]["function"]["arguments"] = json.dumps({"command": "id"})
        with self.assertRaisesRegex(ValueError, "operations"):
            check_pair(pair, False)
        with self.assertRaisesRegex(ValueError, "unexpected check"):
            check_pair(self.pair, True)

    def test_temporal_normalization_never_rewrites_a_model_action(self):
        expected = self.pair["separate"]
        raw = deepcopy(expected)
        raw["messages"][3]["content"] = "exit 0\nfull log: /scratch/outputs/cmd-xyz.log\nsource\n"
        raw["messages"][5]["content"] += "\n[elapsed 1.2s]"
        tail = [dict(role="assistant", reasoning_content="native"),
                dict(role="tool", content="exit 0\nfull log: /real/cmd-xyz.log\n[elapsed 2.7s]")]
        raw["messages"].extend(tail)
        self.assertEqual(continuation(raw, expected)["messages"], expected["messages"] + tail)
        raw["messages"][3]["content"] = raw["messages"][3]["content"].replace("/scratch/outputs", "$JEEVES_OUTPUTS")
        self.assertEqual(continuation(raw, expected)["messages"], expected["messages"] + tail)
        with self.assertRaises(ValueError):
            continuation(raw, self.pair["compound"])


def step(rev, identity=None, *, seed=False):
    actions = [] if identity is None else [
        dict(same_io_id=identity, known_test=True, exec_demo=False, kind="test")
    ]
    return dict(revision=rev, same_seed=seed, actions=actions, scope="candidate", input=15, output=5)


class Accounting(unittest.TestCase):
    def test_repeat_requires_unchanged_workspace_and_matching_command_and_outputs(self):
        run = dict(case="code-06", start="complete", arm="separate",
                   grades=[dict(verified=False), dict(verified=True), dict(verified=False)],
                   steps=[step(1, 7, seed=True), step(1, 7, seed=True), step(2, 8), step(2, 7),
                          step(1, 7, seed=True), step(1, seed=True)], calls=5, elapsed=100, delivered=True)
        self.assertEqual(list(classify(run)), ["check", "repeat", "regression", "check", "repair", "answer"])
        result = describe(run)
        self.assertEqual(result["first_pass"], 0)
        self.assertEqual(result["first_loss"], 3)
        self.assertFalse(result["kept_passing"])
        self.assertTrue(result["final_verified"])
        self.assertEqual(result["tokens_by_decision"]["repeat"], 20)

    def test_uncorrected_seed_is_not_a_repair_and_late_loss_is_not_delivery(self):
        run = dict(case="code-11", start="partial", arm="compound",
                   grades=[dict(verified=False), dict(verified=False), dict(verified=True)],
                   steps=[step(1, seed=True)], calls=0, elapsed=100, delivered=False)
        self.assertIsNone(describe(run)["first_pass"])
        self.assertIsNone(describe(run)["after_first_pass"])
        run.update(steps=[step(2, 3), step(1, 4, seed=True), step(1, seed=True)], calls=2)
        result = describe(run)
        self.assertEqual((result["first_pass"], result["first_loss"], result["after_first_pass"]), (1, 2, 40))
        self.assertFalse(result["repaired"] or result["delivered"])


class RecordedPostEdit(unittest.TestCase):
    """Check the eight paid continuations from non-text records only."""

    @classmethod
    def setUpClass(cls):
        cls.runs = load()
        cls.fixtures = json.loads((DATA / "protocol.json").read_bytes())["plan"]["fixtures"]

    def test_real_pairs_share_inputs_and_only_model_calls_are_billed(self):
        for i, fixture in enumerate(self.fixtures):
            a, b = self.runs[2 * i:2 * i + 2]
            self.assertEqual(a["workspace"], b["workspace"])
            self.assertEqual(fixture["sizes"]["separate"] - fixture["sizes"]["compound"], 165)
            for run in (a, b):
                self.assertEqual(run["cli_requests"], run["requests"] + 1 + int(bool(run["blocked"])))
                self.assertEqual([s["reused"] for s in run["steps"]], [False] + [True] * (run["requests"] - 1))
                self.assertEqual({s["anchors"] for s in run["steps"]}, {5 if run["case"] == "code-06" else 20})
                self.assertTrue(all(not s["new_anchors"] for s in run["steps"][1:]))
                self.assertEqual(sum(describe(run)["tokens_by_decision"].values()), run["inputs"] + run["outputs"])
        data = totals(self.runs)
        self.assertEqual((data["requests"], data["calls"], data["input"], data["output"]), (70, 96, 732603, 33522))
        self.assertEqual((data["kept"], data["repaired"], data["final_verified"], data["delivered"]), (4, 1, 5, 3))
        self.assertEqual(data["tokens_per_delivery"], 255375)

    def test_sphinx_later_returns_to_original_source_not_faulty_seed(self):
        delivered, lost = self.runs[:2]
        self.assertTrue(delivered["delivered"])
        self.assertFalse(lost["grades"][1]["checks"]["identifiers"])
        self.assertEqual(lost["grades"][1]["official"], "passed")
        self.assertEqual([s["revision"] for s in lost["steps"]], [1] * 6 + [2] * 5 + [0])
        self.assertFalse(lost["steps"][-1]["same_seed"])
        result = describe(lost)
        self.assertEqual((result["first_pass"], result["first_loss"], result["after_first_pass"]), (7, 12, 69641))
        self.assertFalse(result["repaired"] or result["delivered"])
        self.assertEqual(lost["blocked"], dict(step=13, sent=False, stage="local"))

    def test_correct_django_patch_can_still_lack_delivery(self):
        paired = self.runs[2:4]
        self.assertTrue(all(describe(r)["kept_exactly"] for r in paired))
        self.assertIsNone(totals(paired)["tokens_per_delivery"])
        after_check = paired[1]["steps"][3:]
        self.assertEqual(paired[1]["steps"][2]["actions"][0]["outcome"], "passed")
        self.assertEqual(list(classify(paired[1]))[3:], [
            "new_matches", "new_matches", "no_matches", "new_matches", "new_matches", "unconfirmed"
        ])
        self.assertEqual(sum(s["input"] + s["output"] for s in after_check), 92487)

    def test_same_startup_error_with_different_commands_is_not_an_exact_repeat(self):
        run = self.runs[6]
        checks = run["steps"][5:8]
        actions = [s["actions"][0] for s in checks]
        self.assertEqual([a["status"] for a in actions], [0, 0, 0])
        self.assertEqual({a["outcome"] for a in actions}, {"startup"})
        self.assertEqual(len({a["command_id"] for a in actions}), 3)
        self.assertNotEqual(actions[0]["output_id"], 0)
        self.assertEqual(len({a["output_id"] for a in actions}), 1)
        self.assertEqual(list(classify(run))[5:8], ["check"] * 3)
        self.assertEqual(sum(s["input"] + s["output"] for s in checks), 36489)
        self.assertTrue(all(s["same_seed"] for r in self.runs[6:] for s in r["steps"]))

    def test_post_pass_totals_include_answers_and_censored_work_without_counting_the_repair(self):
        groups = []
        for run in self.runs:
            row = describe(run)
            first = row["first_pass"]
            if first is None:
                self.assertIsNone(row["after_first_pass"])
                continue
            tail = list(zip(row["decisions"], run["steps"]))[first:]
            self.assertEqual(sum(s["input"] + s["output"] for _, s in tail), row["after_first_pass"])
            groups.extend(tail)
        self.assertEqual(len(groups), 39)
        self.assertEqual(sum(s["input"] + s["output"] for _, s in groups), 434044)
        self.assertEqual(sum(s["input"] + s["output"] for _, s in groups if s["actions"]), 409748)
        self.assertEqual(sum(s["input"] + s["output"] for kind, s in groups
                             if kind in ("no_matches", "old_matches_only")), 56054)

    def test_wrong_handoff_grades_and_fabricated_delivery_fail_closed(self):
        run = self.runs[1]
        for key, value in (("first_wire", self.runs[0]["first_wire"]), ("setup_status", [0, 0, 0, 0]),
                           ("delivered", True), ("blocked", None), ("receipts", 0), ("outputs", 0)):
            with self.subTest(key=key), self.assertRaises(ValueError):
                validate(dict(run, **{key: value}), self.fixtures[0])
        tampered = deepcopy(run)
        tampered["grades"][1]["checks"]["identifiers"] = True
        with self.assertRaisesRegex(ValueError, "incorrect grade"):
            validate(tampered, self.fixtures[0])

    def test_django_launch_controls_are_offline_and_cannot_decide_correctness(self):
        probe = json.loads((DATA / "launch.json").read_bytes())
        self.assertEqual((probe["mode"], probe["case"], probe["image"]),
                         ("offline scripted CLI", "code-11", self.runs[0]["image"]))
        commands = probe["commands"]
        self.assertEqual(commands["tests"], commands["root"].replace("cd . ", "cd tests "))
        self.assertEqual(commands["piped"], commands["tests"] + " | tail -n 20")
        tools = next(r["tools_sha256"] for r in rows("tasks") if r["case"] == probe["case"])
        fixtures = {f["start"]: f for f in self.fixtures if f["case"] == probe["case"]}
        self.assertEqual(set(probe["conditions"]), {"cwd", "pinned"})
        for name, arm in probe["conditions"].items():
            self.assertEqual(arm["tools"] == tools, name == "cwd")
            self.assertEqual([t["start"] for t in arm["trials"]], ["partial", "complete"])
            for trial in arm["trials"]:
                seed = fixtures[trial["start"]]
                self.assertEqual(trial["seed_workspace"], seed["workspace"])
                self.assertEqual(seed["grade"]["checks"]["narrow"], trial["start"] == "complete")
                results = trial["results"]
                order = ["root", "tests", "piped"]
                self.assertEqual([x["name"] for x in results], order if trial["start"] == "partial" else order[::-1])
                if name == "cwd":
                    self.assertTrue(trial["tests_and_piped_text_equal"])
                for x in results:
                    broken = name == "cwd" and x["name"] != "root"
                    self.assertIs(x["django_import_error"], broken)
                    self.assertEqual(x["exit"], int(broken and x["name"] == "tests"))
                    self.assertEqual(x["tests_passed"], 0 if broken else 42)
