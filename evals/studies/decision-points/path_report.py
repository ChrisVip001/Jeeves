"""Audit the six first-edit trials offline. Never execute a proposed command or contact a provider."""

import argparse
from collections import Counter
import difflib
import json
from pathlib import Path

from controls import alternate
from edge_checks import CHECKS
from edit_controls import before_edit, digest, example, groups, near_miss, pipeline
from edit_path import summarize
from flash_trial import INPUT, MODEL, OUTPUT, REQUESTS, SECONDS
from nodes import NODES, fingerprint
from rebuild import histories
from report import HERE, require, total

DATA = HERE / "first-edit"
CASES = ("code-11", "code-06")


def load():
    protocol = json.loads((DATA / "protocol.json").read_bytes())
    prior = json.loads((HERE / "study.json").read_bytes())
    require(protocol["builds"]["current"] == prior["builds"]["repeat"], "baseline changed")
    require(protocol["model"] == MODEL and protocol["tools"] == ["bash"]
            and protocol["thinking"] == "enabled" and protocol["effort"] == "medium", "contract")
    require(protocol["per_task"] == dict(requests=REQUESTS, seconds=SECONDS, input=INPUT, output=OUTPUT)
            and protocol["round"] == dict(tasks=6, input=1_152_000, output=73_700), "limits")
    require(protocol["cases"] == [*CASES, *reversed(CASES), *CASES]
            and protocol["arms"] == ["current"] * 2 + ["ablation"] * 4, "schedule")
    for name in ("runs.json", "decisions.jsonl", "controls.json", "examples.json", "pipeline.json"):
        require(digest((DATA / name).read_text()) == protocol["fingerprints"][name], name)
    require(digest((HERE / "tasks.csv").read_bytes().decode()) == protocol["original_inputs"], "tasks")
    runs = json.loads((DATA / "runs.json").read_bytes())
    steps = [json.loads(line) for line in (DATA / "decisions.jsonl").read_bytes().splitlines()]
    require(len(runs) == 6 and total(runs, "requests") == len(steps), "missing run or request")
    require(total(runs, "inputs") <= 1_152_000 and total(runs, "outputs") <= 73_700, "round limit")
    for i, run in enumerate(runs, 1):
        require(run["ordinal"] == i and run["case"] == protocol["cases"][i - 1]
                and run["arm"] == protocol["arms"][i - 1]
                and run["image"] == protocol["builds"][run["arm"]] and run["model"] == MODEL, "build")
        run["steps"] = [s for s in steps if s["run"] == i]
        validate(run)
    return runs


def validate(run):
    """This particular archive contains only complete replies and local stops."""
    steps = run["steps"]
    require(0 < len(steps) == run["requests"] <= REQUESTS and 0 < run["elapsed"] <= 1000 * SECONDS,
            "per-task limit")
    require(run["stop"] == "input_reserve" and run["terminal"] == "error"
            and run["blocked"]["stage"] == "local" and run["blocked"]["sent"] is False
            and run["blocked"]["step"] == len(steps) + 1, "unexpected submission")
    require(run["calls"] == run["receipts"] == total(steps, "proposed"), "unpaired calls")
    require([s["step"] for s in steps] == list(range(1, len(steps) + 1)), "decision order")
    inputs = outputs = anchors = 0
    for s in steps:
        require(s["sent"] is True and s["stage"] == "received" and s["status"] == 200, "receipt")
        require(s["reused"] == (s["step"] > 1) and len(s["setup"]) == int(not s["reused"])
                and all("error" not in attempt for attempt in s["setup"]), "connection")
        require(inputs + s["wire"] + 1024 <= INPUT and OUTPUT - outputs >= 64, "local reserve")
        require(0 <= s["cached"] <= s["input"] and 0 <= s["output"] <= OUTPUT - outputs, "usage")
        inputs += s["input"]
        outputs += s["output"]
        anchors += s["new_anchors"]
        require(0 <= s["new_anchors"] <= s["new_source"] and anchors == s["anchors"] <= run["anchors"],
                "anchor count")
        require(s["proposed"] == len(s["actions"]) > 0 and s["stop"] == "tool_calls", "action group")
        grade = run["grades"][s["revision"]]
        require(grade == {"official": s["scope"], "verified": False} and s["scope"] in ("stale", "scope")
                and (s["files"] == 0) == (s["scope"] == "stale") and not s["target"], "revision")
    require(inputs == run["inputs"] <= INPUT and outputs == run["outputs"] <= OUTPUT, "usage total")
    facts = summarize(run["anchors"], steps, run["grades"])
    require(not run["delivered"] and all(run[k] == v for k, v in facts.items()), "first edit or delivery")


def measure(runs):
    summary = Counter()
    for r in runs:
        steps = r["steps"]
        located = r["located"]
        actions = [a for s in steps for a in s["actions"]]
        summary.update(tasks=1, requests=len(steps), calls=len(actions),
                       inputs=r["inputs"], outputs=r["outputs"], cached=total(steps, "cached"),
                       ms=r["elapsed"], reused=total(steps, "reused"), edits=int(r["first_edit"] is not None),
                       verified=int(r["final_verified"]), delivered=int(r["delivered"]),
                       scope=int(any(s["scope"] == "scope" for s in steps)),
                       repeated_commands=len(actions) - len({a["command_id"] for a in actions}))
        ids = [a["output_id"] for a in actions if a["output_id"]]
        summary["repeated_nonempty_outputs"] += len(ids) - len(set(ids))
        if located is None:
            continue
        window = steps[located - 1:]
        summary.update(decisions=r["gap"], tokens_after_location=r["gap_tokens"],
                       located_input=total(window, "input"), located_cache=total(window, "cached"),
                       located_output=total(window, "output"),
                       starting_input=window[0]["input"] * len(window))
        # A response at t chooses actions. Only a later model response confirms the t receipts.
        for step in window:
            summary.update(a["kind"] for a in step["actions"])
        for i, seen in enumerate(window[1:], 1):
            source, tests = bool(seen["new_source"]), bool(seen["new_tests"])
            label = ("both" if tests else "production_only") if source else ("tests_only" if tests else "neither")
            summary[label] += 1
            summary["confirmed"] += 1
            # Exact arithmetic on reported lengths, not attribution to a particular tool or text.
            growth = seen["input"] - window[i - 1]["input"]
            bucket = "growth_with_matches" if source or tests else "growth_without_matches"
            summary[bucket] += growth * (len(window) - i)
            if label == "neither":
                summary["tokens_following_neither"] += seen["input"] + seen["output"]
    require(summary["starting_input"] + summary["growth_with_matches"] + summary["growth_without_matches"]
            == summary["located_input"], "input decomposition")
    tokens = summary["inputs"] + summary["outputs"]
    return dict(summary, tokens=tokens,
                tokens_per_delivery=tokens / summary["delivered"] if summary["delivered"] else None)


def controls(inputs=None):
    data = json.loads((DATA / "controls.json").read_bytes())
    require(data["selects"] == {"original": 1, "primary": 3, "listener": 3, "complete": 1}, "SQL")
    require([r["case"] for r in data["controls"]] == list(CASES), "control tasks")
    prefixes = dict(histories(inputs)) if inputs is not None else None
    pipes = json.loads((DATA / "pipeline.json").read_bytes())
    require([p["case"] for p in pipes] == list(CASES), "pipeline cases")
    for p in pipes:
        case = p["case"]
        require(p["default"] == [0, 0, 0, 0] and p["pipefail"] == [1, 1, 0, 141], "pipeline statuses")
        require(digest(p["example_output"]) == p["stdout"][0] and digest("ok\n") == p["stdout"][-1],
                "pipeline output")
        require([digest(pipeline(case, pipefail=v)) for v in (False, True)] == p["scripts"], "scripts")
        if prefixes is not None:
            rebuilt = [before_edit(prefixes[case], p["example_output"], v) for v in (0, 1)]
            require(list(map(fingerprint, rebuilt)) == p["normalized_prefixes"], "pre-edit messages")
    for r in data["controls"]:
        case = r["case"]
        require(r["samples"][2] == r["samples"][3] and len(set(r["patches"])) == 3, "contrast")
        require(r["revisions"] == [0, 1, 2, 3, 3] and r["calls"] == 8 and r["requests"] == 5
                and r["located"] == r["first_edit"] == 2 and r["first_verified"] == 4
                and r["delivered"] and r["final_verified"], "scripted timeline")
        for i, grade in enumerate(r["grades"][1:], 1):
            checks = grade["checks"]
            require(set(checks) == set(CHECKS[case]) and all(type(x) is bool for x in checks.values()),
                    "control checks")
            passed = bool(grade["target"] and grade["controls"] == grade["required"] and grade["exit"] == "exit 0")
            require(passed == (grade["official"] == "passed") and all(checks.values()) == (i == 3)
                    and grade["verified"] == (passed and all(checks.values())), "control grade")
        if inputs is not None:
            path = NODES[case].path
            source = (inputs / case / "source.py").read_bytes().decode()
            variants = [alternate(case, source, complete=False), near_miss(case, source),
                        alternate(case, source, complete=True)]
            patches = ["".join(difflib.unified_diff(source.splitlines(True), variant.splitlines(True),
                                                    "a/" + path, "b/" + path)) for variant in variants]
            require([digest(x) for x in patches] == r["patches"] and len(list(groups(case, source))) == 4,
                    "control patch")
    return {r["case"]: r["first_verified"] for r in data["controls"]}


def contrasts():
    """Compare complete outputs. Matching a correct example need not mean the change is correct."""
    rows = json.loads((DATA / "examples.json").read_bytes())
    require([(r["case"], r["contrast"]) for r in rows] ==
            [(case, flag) for case in CASES for flag in (False, True)], "example pairs")
    result = Counter()
    for r in rows:
        require(digest(example(r["case"], r["contrast"])) == r["fixture"], "example changed")
        samples = r["samples"]
        require(set(samples) == {"original", "partial", "near", "complete"}, "example variants")
        expected = samples["complete"]["sha256"]
        require(all(samples[v]["sha256"] != expected for v in ("original", "partial")), "control collision")
        key = "contrast" if r["contrast"] else "ordinary"
        result[key] += int(samples["near"]["sha256"] != expected)
    return dict(result)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--inputs", type=Path, help="reconstruct control patches from pinned public inputs")
    runs = load()
    groups_report = {name: measure([r for r in runs if name in (r["case"], r["arm"])])
                     for name in (*CASES, "current", "ablation")}
    print(json.dumps(dict(live=measure(runs), groups=groups_report, examples_distinguishing_near_miss=contrasts(),
                          fixture_first_verified=controls(parser.parse_args().inputs)), indent=2))
