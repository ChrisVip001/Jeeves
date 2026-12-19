"""Audit native Flash continuations without a provider, shell, model text or reference patch."""

import argparse
import hashlib
import json
from pathlib import Path

from edge_checks import CHECKS
from edit_path import summarize
from feedback import CAPTURES, ORDER, paired_requests
from flash_trial import INPUT, MODEL, OUTPUT, REQUESTS, SECONDS, encode
from nodes import fingerprint
from rebuild import histories
from report import HERE, require, rows, total

DATA = HERE / "exit-status"
CONTROLS = {r["case"]: int(r["controls"]) for r in rows("tasks")}


def check_grade(case, grade):
    kind = grade["official"]
    if kind in ("stale", "scope"):
        require(grade == dict(official=kind, verified=False), "graded an ineligible revision")
        return
    checks = grade["checks"]
    require(set(checks) == set(CHECKS[case]) and all(type(v) is bool for v in checks.values()),
            "incomplete supplemental checks")
    require(grade["required"] == CONTROLS[case] and 0 <= grade["controls"] <= grade["required"]
            and grade["target"] in (0, 1) and grade["exit"] in ("exit 0", "exit 1"), "test totals")
    passed = bool(grade["target"] and grade["controls"] == grade["required"] and grade["exit"] == "exit 0")
    require(kind == ("passed" if passed else "failed_tests")
            and grade["supplemental"] == ("passed" if all(checks.values()) else "failed")
            and grade["verified"] is (passed and all(checks.values())), "incorrect grade")


def controls():
    """These post-run CLI controls measure status visibility, not model decisions."""
    data = json.loads((DATA / "controls.json").read_bytes())
    example = 'bash "$TMPDIR/observe.sh"'
    require(data["groups"] == {"compound": [example + "; :"], "separate": [example, ":"]}, "control calls")
    observed = data["cases"]
    variants = ("original", "partial", "complete", "reference")
    require([(r["case"], r["variant"]) for r in observed]
            == [(k, v) for k in ("code-11", "code-06") for v in variants], "missing control")
    for r in observed:
        case, variant = r["case"], r["variant"]
        check_grade(case, r["grade"])
        passed = variant in ("complete", "reference")
        require(r["grade"]["verified"] is passed and r["compound"] == [0]
                and r["separate"] == [int(not passed), 0], "lost status")
        if case == "code-06" and variant == "partial":
            require(r["grade"]["official"] == "passed" and not r["grade"]["checks"]["identifiers"],
                    "identifier control")
        else:
            require(r["output"] == CAPTURES[case]["stdout"][min(2, variants.index(variant))], "demo output")
    return dict(snapshots=len(observed), hidden=sum(r["compound"][0] != r["separate"][0] for r in observed))


def validate(run):
    steps, grades = run["steps"], run["grades"]
    require(run["first_observation"] == [0, run["exit"]] and run["setup_calls"] == 2,
            "setup status")
    require(0 < len(steps) == run["requests"] <= REQUESTS and 0 < run["elapsed"] <= 1000 * SECONDS,
            "missing reply or exceeded limit")
    require(run["calls"] == run["receipts"] == total(steps, "proposed"), "call pairing")
    require(run["cli_requests"] == 1 + len(steps) + int(run["blocked"] is not None) <= REQUESTS,
            "local request count")
    for grade in grades:
        check_grade(run["case"], grade)
    require(grades[0]["official"] == "stale" and
            {0, *(s["revision"] for s in steps)} == set(range(len(grades))), "revision coverage")
    inputs = outputs = anchors = 0
    for i, step in enumerate(steps, 1):
        require(step["step"] == i and step["sent"] is True and step["status"] == 200
                and step["stage"] == "received", "unconfirmed reply")
        require(step["reused"] is (i > 1) and len(step["setup"]) == int(i == 1)
                and all("error" not in attempt for attempt in step["setup"]), "connection accounting")
        require(0 <= step["at_ms"] <= step["response_ms"] <= step["ready_ms"]
                and (i == 1 or step["at_ms"] >= steps[i - 2]["ready_ms"]), "disordered timeline")
        require(inputs + step["wire"] + 1024 <= INPUT and OUTPUT - outputs >= 64
                and 0 <= step["cached"] <= step["input"] and 0 <= step["output"] <= OUTPUT - outputs,
                "usage")
        inputs += step["input"]
        outputs += step["output"]
        anchors += step["new_anchors"]
        require(0 <= step["new_anchors"] <= step["new_source"]
                and anchors == step["anchors"] == run["anchors"] > 0, "unmatched initial source")
        require(step["proposed"] == len(step["actions"]) and
                (step["proposed"] > 0 or i == len(steps)), "missing action")
        require(step["stop"] == ("tool_calls" if step["proposed"] else "stop") and all(
            type(a["status"]) is int and a["ok"] is (a["status"] == 0) for a in step["actions"]
        ), "receipt status")
        grade = grades[step["revision"]]
        expected = grade["official"] if grade["official"] in ("scope", "stale") else "candidate"
        require(step["scope"] == expected and (step["files"] == 0) == (expected == "stale")
                and step["touched"] == step["target"], "workspace mismatch")
    require(inputs == run["inputs"] <= INPUT and outputs == run["outputs"] <= OUTPUT, "usage totals")
    facts = summarize(run["anchors"], steps, grades)
    require(all(run[k] == value for k, value in facts.items()), "first edit or final verification")
    if run["blocked"] is not None:
        require(run["blocked"]["sent"] is False and run["blocked"]["stage"] == "local"
                and run["blocked"]["step"] == len(steps) + 1 and run["stop"] in ("input_reserve", "limit")
                and run["terminal"] == "error", "ambiguous submission")
    else:
        require(run["terminal"] == run["stop"] == "completed" and steps[-1]["stop"] == "stop"
                and steps[-1]["proposed"] == 0, "no normal answer")
    require(run["delivered"] is (run["final_verified"] and run["terminal"] == "completed"), "delivery")


def load(inputs=None):
    protocol = json.loads((DATA / "protocol.json").read_bytes())
    plan = protocol["plan"]
    require(fingerprint(plan) == protocol["lock"], "changed plan")
    require(plan["model"] == MODEL and plan["effort"] == "medium" and plan["thinking"] == "enabled"
            and plan["tools"] == ["bash"] and plan["order"] == list(map(list, ORDER)), "contract")
    require(plan["per_task"] == dict(requests=REQUESTS, seconds=SECONDS, input=INPUT, output=OUTPUT)
            and plan["round"] == dict(tasks=4, input=768000, output=49200), "limits")
    require(plan["image"] == json.loads((HERE / "study.json").read_bytes())["builds"]["repeat"], "image")
    for name in ("runs.json", "decisions.jsonl", "controls.json"):
        require(hashlib.sha256((DATA / name).read_bytes()).hexdigest() == protocol["sha256"][name], name)
    runs = json.loads((DATA / "runs.json").read_bytes())
    steps = [json.loads(line) for line in (DATA / "decisions.jsonl").read_bytes().splitlines()]
    require(len(runs) == len(ORDER) and total(runs, "requests") == len(steps), "incomplete schedule")
    require(total(runs, "inputs") <= 768000 and total(runs, "outputs") <= 49200, "round limits")
    sizes = {}
    if inputs is not None:
        for case, history in histories(inputs):
            if case in plan["first_requests"]:
                pair = paired_requests(case, history, plan["root"])
                require(list(map(fingerprint, pair)) == plan["first_requests"][case], "wire hashes")
                sizes[case] = len(encode(pair[0]))
    for i, (run, (case, status)) in enumerate(zip(runs, ORDER), 1):
        require(run["ordinal"] == i and run["case"] == case and run["exit"] == status
                and run["model"] == MODEL and run["image"] == plan["image"], "wrong arm")
        require(run["first_wire"] == plan["first_requests"][case][status], "first request")
        run["steps"] = [s for s in steps if s["run"] == i]
        validate(run)
        if inputs is not None:
            require(sizes[case] == run["steps"][0]["wire"], "first wire size")
    for left, right in (runs[:2], runs[2:]):
        require(left["steps"][0]["wire"] == right["steps"][0]["wire"]
                and left["first_wire"] != right["first_wire"], "unpaired first request")
    return runs


def describe(run):
    steps = run["steps"]
    edit = run["first_edit"]
    correct = run["first_verified"]
    # The first request already contains the setup. A fresh match in request i
    # describes the previous group. A missing reply cannot confirm its receipts.
    seen = steps[1:edit] if edit else steps[1:]
    changed = next((s["step"] for s in steps if s["target"]), None)
    return dict(
        case=run["case"], exit=run["exit"], first_actions=[a["kind"] for a in steps[0]["actions"]],
        target_change=changed, first_edit=edit, first_verified=correct, delivered=run["delivered"],
        first_regression=next((s["step"] for s in steps[correct:] if s["scope"] == "candidate"
                               and not run["grades"][s["revision"]]["verified"]), None) if correct else None,
        final_verified=run["final_verified"],
        first_edit_ms=steps[edit - 1]["ready_ms"] if edit else None,
        first_verified_ms=steps[correct - 1]["ready_ms"] if correct else None,
        pre_edit_observations=len(seen),
        pre_edit_new_matches=sum(bool(s["new_source"] or s["new_tests"]) for s in seen),
        pre_edit_repeat_only=sum(bool(s["old_source"] and not (s["new_source"] or s["new_tests"])) for s in seen),
        scope=any(s["scope"] == "scope" for s in steps), stop=run["stop"],
        requests=run["requests"], calls=run["calls"], tokens=run["inputs"] + run["outputs"],
        post_edit_tokens=total(steps[edit:], "input") + total(steps[edit:], "output") if edit else None,
        cached=total(steps, "cached"), elapsed_ms=run["elapsed"],
    )


def totals(runs):
    delivered = total(runs, "delivered")
    inputs, outputs = total(runs, "inputs"), total(runs, "outputs")
    return dict(
        tasks=len(runs), edits=sum(r["first_edit"] is not None for r in runs),
        verified=total(runs, "final_verified"), delivered=delivered,
        requests=total(runs, "requests"), calls=total(runs, "calls"), inputs=inputs, outputs=outputs,
        cached=sum(total(r["steps"], "cached") for r in runs), ms=total(runs, "elapsed"),
        tokens_per_delivery=(inputs + outputs) / delivered if delivered else None,
    )


def matched(pair):
    """Descriptive comparison. A later pass outside the shared window stays in the raw results."""
    left, right = pair
    require(left["case"] == right["case"] and {left["exit"], right["exit"]} == {0, 1}, "wrong pair")
    end = min(len(r["steps"]) for r in pair)
    require(end > 0, "missing decision")
    result = {}
    for run in pair:
        steps = run["steps"][:end]
        # Receipt groups seen by decisions 2..end. Exclude the initial fixture and
        # outputs not yet visible to the model at this horizon.
        result[run["exit"]] = dict(
            decisions=end, calls=total(steps, "proposed"),
            edited=any(s["scope"] == "candidate" for s in steps),
            passed=any(run["grades"][s["revision"]]["verified"] for s in steps),
            new_source=total(steps[1:], "new_source"), new_tests=total(steps[1:], "new_tests"),
            old_source=total(steps[1:], "old_source"), tokens=total(steps, "input") + total(steps, "output"),
            visible_action_bytes=sum(a["bytes"] for s in steps[:-1] for a in s["actions"]),
        )
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--inputs", type=Path, help="rebuild the four exact first requests from public files")
    trials = load(parser.parse_args().inputs)
    print(json.dumps(dict(
        runs=[describe(r) for r in trials],
        common_window={pair[0]["case"]: matched(pair) for pair in (trials[:2], trials[2:])},
        by_exit={code: totals([r for r in trials if r["exit"] == code]) for code in (0, 1)},
        total=totals(trials), offline=controls(),
    ), indent=2))
