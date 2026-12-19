"""Audit only redacted rows. Reconstruct initial requests with --inputs, never call a provider."""

import argparse
import hashlib
import json
from pathlib import Path

from after_pass import summary
from assertion_feedback import ARMS, ORDER, paired, project, script
from edit_controls import digest
from feedback_report import check_grade
from flash_trial import INPUT, MODEL, OUTPUT, REQUESTS, SECONDS, encode
from nodes import fingerprint
from post_edit import PAIRS, seed
from post_edit_report import DATA as BASE, describe, totals, validate
from rebuild import histories
from report import HERE, require, rows, total

DATA = HERE / "assertions"


def counterexample(case, source):
    """Rebuild the post-run negative controls. Never part of the live requests."""
    code = seed(case, "complete", source)
    if case == "code-11":
        return code.replace("signals.pre_delete, signals.post_delete, signals.m2m_changed",
                            "signals.pre_delete, signals.m2m_changed", 1)
    field = "            seen = set()\n"
    loop = "        for message in self.messages:\n"
    require(code.count(field) == code.count(loop) == 1, "unknown catalog layout")
    return code.replace(field, "").replace(loop, "        seen = set()\n" + loop)


def verify_controls(plan, inputs):
    controls = json.loads((DATA / "controls.json").read_bytes())
    require([r["case"] for r in controls] == ["code-06", "code-11"], "missing negative control")
    for row, failure in zip(controls, ("separate", "post")):
        case, grade = row["case"], row["grade"]
        f, = (x for x in plan["fixtures"] if x["case"] == case and x["start"] == "complete")
        check_grade(case, grade)
        require(row["script"] == f["script"] and row["status"] == "exit 0"
                and row["demo"] == digest(f["output"] + f["detail"]), "different public result")
        require(all(row[k] != f[k] for k in ("patch", "target", "workspace"))
                and not grade["verified"] and [k for k, ok in grade["checks"].items() if not ok] == [failure],
                "missing counterexample")
        if inputs is not None:
            source = (inputs / case / "source.py").read_bytes().decode()
            require(row["target"] == digest(counterexample(case, source)), "different counterexample")


def verify_plan(plan, inputs=None):
    previous = json.loads((BASE / "protocol.json").read_bytes())["plan"]
    require(plan["image"] == previous["image"] and plan["model"] == MODEL and plan["effort"] == "medium"
            and plan["thinking"] == "enabled" and plan["tools"] == ["bash"], "changed agent")
    require(plan["authorized"] == dict(tasks=8, input=1536000, output=98300)
            and plan["task"] == dict(requests=REQUESTS, seconds=SECONDS, input=INPUT, output=OUTPUT), "limits")
    require(plan["order"] == list(map(list, ORDER)) and len(plan["probes"]) == len(plan["fixtures"]) == 4,
            "wrong schedule")
    tools = {row["case"]: row["tools_sha256"] for row in rows("tasks")}
    public = dict(histories(inputs)) if inputs is not None else None
    bound = {}
    for i, (case, start) in enumerate(PAIRS):
        f, probe = plan["fixtures"][i], plan["probes"][i]
        require(all(f[key] == previous["fixtures"][i][key]
                    for key in ("case", "start", "workspace", "target", "patch", "grade", "output")), "seed drift")
        require(f["case"] == case and f["start"] == start and f["script"] == digest(script(case)), "script drift")
        require(probe["workspace"] == f["workspace"] and probe["case"] == case and probe["start"] == start
                and probe["image"] == plan["image"] and probe["tools"] == tools[case] != probe["bound"]
                and probe["bound"] == bound.setdefault(case, probe["bound"]), "environment drift")
        expected = ("root", "tests", "piped" if case == "code-11" else "module")
        require(probe["reverse"] is (start == "complete"), "launch order")
        require(set(probe["checks"]) == set(expected) == set(probe["commands"]), "missing launch")
        for check in probe["checks"].values():
            require(check["status"] == "exit 0" and not check["traceback"]
                    and not check["import_error"] and not check["module_message"]
                    and check["result"] == "passed" and check["tests"] == (42 if case == "code-11" else 6),
                    "failed launch")
        require(f["sizes"]["assertion"] - f["sizes"]["raw"] == len(encode(f["detail"])) - 2, "receipt size")
        if public is not None:
            source = (inputs / case / "source.py").read_bytes().decode()
            pair = paired(case, start, public[case], source, f["output"], f["detail"], plan["root"])
            for arm in ARMS:
                body = project(pair["assertion"], pair, arm)
                require(fingerprint(body) == f["wires"][arm] and len(encode(body)) == f["sizes"][arm],
                        "wrong first request")


def load(inputs=None):
    protocol = json.loads((DATA / "protocol.json").read_bytes())
    plan, offline = protocol["plan"], protocol["offline"]
    require(fingerprint(plan) == protocol["lock"] == offline["schedule"] and
            fingerprint(offline) == protocol["preflight"] and len(offline["rehearsal"]) == len(ORDER), "lock")
    verify_plan(plan, inputs)
    for name in ("runs.json", "decisions.jsonl", "controls.json"):
        require(hashlib.sha256((DATA / name).read_bytes()).hexdigest() == protocol["sha256"][name], name)
    verify_controls(plan, inputs)
    runs = json.loads((DATA / "runs.json").read_bytes())
    steps = [json.loads(x) for x in (DATA / "decisions.jsonl").read_bytes().splitlines()]
    require(len(runs) == len(ORDER) and total(runs, "requests") == len(steps), "incomplete batch")
    for i, (run, key, mock) in enumerate(zip(runs, ORDER, offline["rehearsal"])):
        require((run["case"], run["start"], run["arm"]) == key and run["ordinal"] == i + 1
                and run["model"] == MODEL and run["image"] == plan["image"], "wrong run")
        run["steps"] = [s for s in steps if s["run"] == i + 1]
        validate(run, plan["fixtures"][i // 2])
        expected = ["check", "repeat"] + (["regression"] if run["start"] == "complete" else [])
        require(mock["labels"] == expected + ["repair", "answer"], "missing rehearsal transition")
        require(mock["run"] == i + 1 and mock["workspace"] == run["workspace"]
                and mock["setup"] == run["setup_status"] and mock["wire"] == run["first_wire"], "rehearsal")
    require(total(runs, "inputs") <= 1536000 and total(runs, "outputs") <= 98300, "round limits")
    return runs


def report(runs):
    groups = {}
    for arm in ARMS:
        trials = [r for r in runs if r["arm"] == arm]
        actions = [a for r in trials for s in r["steps"] for a in s["actions"]]
        groups[arm] = dict(totals(trials), windows=summary(trials),
                           demo_hints=sum(any(a["exec_demo"] for s in r["steps"] for a in s["actions"]) for r in trials),
                           import_mentions=total(actions, "django_missing"),
                           import_on_runner=sum(a["django_missing"] and a["known_test"] for a in actions),
                           zero_exit_assertion_mentions=sum(a["assertion_error"] and a["status"] == 0 for a in actions))
    return dict(total=totals(runs), by_group=groups, windows=summary(runs), runs=list(map(describe, runs)),
                truncated=[r["ordinal"] for r in runs if r["steps"][-1]["stop"] == "length"])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--inputs", type=Path, help="fixed local public inputs")
    print(json.dumps(report(load(parser.parse_args().inputs)), indent=2))
