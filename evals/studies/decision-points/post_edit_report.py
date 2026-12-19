"""Audit the post-edit pairs using recorded grades and non-text CLI/provider events."""

import argparse
from collections import Counter
import hashlib
import json
from pathlib import Path

from feedback_report import check_grade
from flash_trial import INPUT, MODEL, OUTPUT, REQUESTS, SECONDS, encode
from nodes import fingerprint
from post_edit import ARMS, CONTROL, ORDER, PAIRS, request_pair, seed
from rebuild import histories
from report import HERE, require, total

DATA = HERE / "post-edit"


def validate(run, fixture):
    steps, grades = run["steps"], run["grades"]
    arm = run["arm"]
    require((run["case"], run["start"]) == (fixture["case"], fixture["start"])
            and run["workspace"] == fixture["workspace"] and run["first_wire"] == fixture["wires"][arm],
            "different starting point")
    expected = [0, 0, 0] if arm == "compound" else [0, 0, int(not fixture["grade"]["verified"]), 0]
    require(run["setup_status"] == expected, "wrong check statuses")
    require(0 < len(steps) == run["requests"] <= REQUESTS and run["elapsed"] <= 1000 * SECONDS
            and run["cli_requests"] == len(steps) + 1 + int(run["blocked"] is not None) <= REQUESTS,
            "request count")
    require(run["calls"] == run["receipts"] == total(steps, "proposed"), "call pairing")
    for grade in grades:
        check_grade(run["case"], grade)
    require(grades[0]["official"] == "stale" and
            {0, *(s["revision"] for s in steps)} == set(range(len(grades))), "missing revision")
    require(steps[0]["wire"] == fixture["sizes"][arm], "first request size")
    inputs = outputs = ready = 0
    original = set()
    observed = {}
    for i, step in enumerate(steps, 1):
        require(step["step"] == i and step["sent"] is True and step["stage"] == "received"
                and step["status"] == 200, "missing provider receipt")
        require(ready <= step["at_ms"] <= step["response_ms"] <= step["ready_ms"], "timeline")
        ready = step["ready_ms"]
        require(inputs + step["wire"] + 1024 <= INPUT and OUTPUT - outputs >= 64
                and 0 <= step["cached"] <= step["input"] and 0 <= step["output"] <= OUTPUT - outputs, "usage")
        inputs += step["input"]
        outputs += step["output"]
        require(step["proposed"] == len(step["actions"]) and (step["proposed"] or i == len(steps)),
                "unpaired actions")
        for action in step["actions"]:
            identity = action["same_io_id"]
            fields = tuple(action[k] for k in ("command_id", "status", "stdout", "stderr"))
            require(identity > 0 and observed.setdefault(identity, fields) == fields, "inconsistent repeat")
            if action["status"] is not None:
                require(action["ok"] is (action["status"] == 0), "receipt status")
        grade = grades[step["revision"]]
        scope = grade["official"] if grade["official"] in ("stale", "scope") else "candidate"
        require(step["scope"] == scope and (step["files"] == 0) == (scope == "stale"), "wrong scope")
        if step["same_seed"]:
            original.add(step["revision"])
            require(grade == fixture["grade"] and step["files"] == 1 and step["target"], "initial grade drift")
    require(len(original) <= 1 and all(s["same_seed"] == (s["revision"] in original) for s in steps),
            "inconsistent seed identity")
    require(inputs == run["inputs"] <= INPUT and outputs == run["outputs"] <= OUTPUT, "usage totals")
    last = steps[-1]
    truncated = last["stop"] == "length" and not last["actions"] and outputs == OUTPUT
    require(all(s["stop"] == "tool_calls" for s in steps if s["actions"]), "unexpected action finish")
    if run["blocked"]:
        # The original adapter reported the local follow-up after a length stop as ValueError.
        # Accept that historical label only with a complete, fully metered truncation record.
        valid_stop = (run["stop"] in ("limit", "ValueError") if truncated
                      else last["actions"] and run["stop"] in ("input_reserve", "limit"))
        require(run["blocked"]["sent"] is False and run["blocked"]["stage"] == "local"
                and run["blocked"]["step"] == len(steps) + 1 and run["terminal"] == "error"
                and not run["answered"] and valid_stop, "unresolved submission")
    else:
        require(run["stop"] == run["terminal"] == "completed" and run["answered"]
                and steps[-1]["stop"] == "stop" and not steps[-1]["actions"], "missing answer")
    verified = grades[steps[-1]["revision"]]["verified"]
    require(run["final_verified"] is verified and
            run["delivered"] is (verified and run["answered"] and run["terminal"] == "completed"), "delivery")


def load(inputs=None):
    protocol = json.loads((DATA / "protocol.json").read_bytes())
    plan = protocol["plan"]
    require(fingerprint(plan) == protocol["lock"] and plan["order"] == list(map(list, ORDER)), "schedule")
    offline = protocol["offline"]
    require(fingerprint(offline) == protocol["preflight"] and offline["schedule"] == protocol["lock"]
            and len(offline["rehearsal"]) == len(ORDER), "preflight")
    require(plan["model"] == MODEL and plan["tools"] == ["bash"] and plan["thinking"] == "enabled"
            and plan["effort"] == "medium" and
            plan["image"] == json.loads((HERE / "study.json").read_bytes())["builds"]["repeat"], "build")
    require(plan["authorized"] == dict(tasks=8, input=1536000, output=98300) and
            plan["task"] == dict(requests=REQUESTS, seconds=SECONDS, input=INPUT, output=OUTPUT), "limits")
    fixtures = {(f["case"], f["start"]): f for f in plan["fixtures"]}
    require(tuple(fixtures) == PAIRS and len(plan["fixtures"]) == 4, "missing seed")
    public = dict(histories(inputs)) if inputs is not None else None
    for (case, start), fixture in fixtures.items():
        check_grade(case, fixture["grade"])
        prior, = (v for v in CONTROL["cases"] if (v["case"], v["variant"]) == (case, start))
        require(fixture["grade"] == prior["grade"] and
                hashlib.sha256(fixture["output"].encode()).hexdigest() == prior["output"], "calibration")
        if public is not None:
            source = (inputs / case / "source.py").read_bytes().decode()
            require(hashlib.sha256(seed(case, start, source).encode()).hexdigest() == fixture["target"], "seed")
            pair = request_pair(case, start, public[case], source, fixture["output"], plan["root"])
            for arm, body in pair.items():
                require(fingerprint(body) == fixture["wires"][arm] and len(encode(body)) == fixture["sizes"][arm],
                        "first wire mismatch")
    for name in ("runs.json", "decisions.jsonl"):
        require(hashlib.sha256((DATA / name).read_bytes()).hexdigest() == protocol["sha256"][name], name)
    runs = json.loads((DATA / "runs.json").read_bytes())
    steps = [json.loads(line) for line in (DATA / "decisions.jsonl").read_bytes().splitlines()]
    require(len(runs) == len(ORDER) and total(runs, "requests") == len(steps), "incomplete schedule")
    for i, (run, expected) in enumerate(zip(runs, ORDER), 1):
        require((run["case"], run["start"], run["arm"]) == expected and run["ordinal"] == i
                and run["model"] == MODEL and run["image"] == plan["image"], "wrong arm")
        run["steps"] = [s for s in steps if s["run"] == i]
        validate(run, fixtures[expected[:2]])
        mock = offline["rehearsal"][i - 1]
        require(mock["run"] == i and mock["wire"] == run["first_wire"]
                and mock["workspace"] == run["workspace"] and mock["setup"] == run["setup_status"],
                "different from CLI rehearsal")
    require(total(runs, "inputs") <= 1536000 and total(runs, "outputs") <= 98300, "round limit")
    return runs


def classify(run):
    """One label per decision. Repetition needs ordered, identical I/O and an unchanged revision.

    Exclude the setup group. A new match belongs to the previous decision and needs
    confirmation in the following request. Tests and rereads can still be useful.
    """
    revision, passed = "seed", run["start"] == "complete"
    seen = set()
    steps = run["steps"]
    for i, step in enumerate(steps):
        current = "seed" if step["same_seed"] else step["revision"]
        ok = run["grades"][step["revision"]]["verified"]
        actions = step["actions"]
        key = current, tuple(a["same_io_id"] for a in actions)
        if not actions:
            label = "truncated" if step.get("stop") == "length" else "answer"
        elif step["scope"] == "scope":
            label = "scope"
        elif current != revision:
            label = ("repair" if ok else "regression") if passed != ok else "change"
        elif key in seen:
            label = "repeat"
        elif any(a["known_test"] or a["exec_demo"] for a in actions):
            label = "check"
        elif all(a["kind"] in ("read", "search") for a in actions):
            following = steps[i + 1] if i + 1 < len(steps) else None
            if not following:
                label = "unconfirmed"
            elif following["new_source"] or following["new_tests"]:
                label = "new_matches"
            elif following["old_source"]:
                label = "old_matches_only"
            else:
                label = "no_matches"
        else:
            label = "other"
        if current == revision and step["scope"] != "scope" and actions:
            seen.add(key)
        revision, passed = current, ok
        yield label


def describe(run):
    steps = run["steps"]
    complete = run["start"] == "complete"
    passed = [complete] + [run["grades"][s["revision"]]["verified"] for s in steps]
    first_pass = next((i for i, ok in enumerate(passed) if ok), None)
    first_loss = next((i for i in range(1, len(passed)) if passed[i - 1] and not passed[i]), None)
    labels = list(classify(run))
    costs = Counter()
    for name, step in zip(labels, steps):
        costs[name] += step["input"] + step["output"]
    return dict(
        case=run["case"], start=run["start"], arm=run["arm"], first_pass=first_pass, first_loss=first_loss,
        kept_exactly=all(s["same_seed"] for s in steps) if complete else None,
        kept_passing=all(passed) if complete else None, repaired=passed[-1] if not complete else None,
        final_verified=passed[-1], delivered=run["delivered"], scope=any(s["scope"] == "scope" for s in steps),
        after_first_pass=sum(s["input"] + s["output"] for s in steps[first_pass:]) if first_pass is not None else None,
        requests=len(steps), calls=run["calls"], tokens=sum(costs.values()), elapsed_ms=run["elapsed"],
        decisions=labels, tokens_by_decision=costs,
    )


def totals(runs):
    rows = [describe(r) for r in runs]
    ok = sum(row["delivered"] for row in rows)
    tokens = total(rows, "tokens")
    return dict(
        runs=len(rows), kept=sum(r["kept_passing"] is True for r in rows),
        repaired=sum(r["repaired"] is True for r in rows), final_verified=total(rows, "final_verified"),
        delivered=ok, requests=total(rows, "requests"), calls=total(rows, "calls"), tokens=tokens,
        input=total(runs, "inputs"), output=total(runs, "outputs"),
        cached=sum(total(r["steps"], "cached") for r in runs), elapsed_ms=total(rows, "elapsed_ms"),
        reused=sum(total(r["steps"], "reused") for r in runs),
        repeats=sum(r["decisions"].count("repeat") for r in rows),
        repeat_tokens=sum(r["tokens_by_decision"]["repeat"] for r in rows),
        tokens_per_delivery=tokens / ok if ok else None,
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--inputs", type=Path, help="public files for reconstructing the eight initial requests")
    trials = load(parser.parse_args().inputs)
    print(json.dumps(dict(
        runs=[describe(r) for r in trials],
        by_group={a: totals([r for r in trials if r["arm"] == a]) for a in ARMS},
        total=totals(trials),
    ), indent=2))
