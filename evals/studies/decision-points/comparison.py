"""Audit the evidence study offline. No provider client, subprocess or project imports."""

import argparse
from collections import Counter, defaultdict
import hashlib
import json
from pathlib import Path

from controls import control_patch
from edge_checks import CHECKS
from experiment import AFTER, BEFORE, FLAGS, INTENTS, ROOT, arms, schedule, views
from nodes import NODES, fingerprint
from rebuild import histories, request_digest
from report import HERE, require, rows, study, total
from samples import reproduction, sample_files

VARIANTS = ("blank", "reference", "partial", "complete")
VALID = (*INTENTS, "answer", "other")


def calibration(data):
    required = {t["case"]: int(t["controls"]) for t in rows("tasks")}
    pairs = [(case, v) for case in NODES for v in VARIANTS]
    require([(t["case"], t["variant"]) for t in data] == pairs, "missing control")
    counts = Counter()
    for t in data:
        k, v = t["case"], t["variant"]
        n = int(t["controls"])
        require(int(t["required"]) == required[k] and 0 <= n <= required[k], "control count")
        require(t["target"] in ("0", "1") and t["exit"] in ("exit 0", "exit 1"), "target or exit")
        base = t["target"] == "1" and n == required[k] and t["exit"] == "exit 0"
        failed = t["failed"].split("|") if t["failed"] else []
        require(failed == [x for x in CHECKS[k] if x in failed], "unknown or duplicate check")
        require(t["official"] == ("passed" if base else "failed_tests"), "base grade")
        require(t["supplemental"] == ("failed" if failed else "passed"), "extra grade")
        accepted = base and not failed
        require(t["verified"] == str(int(accepted)), "unverified credit")
        require(accepted == (v in ("reference", "complete")), "unexpected calibration")
        counts["official"] += base
        counts["verified"] += accepted
        counts["caught"] += base and not accepted
    return dict(cases=len(data), **counts)


def replay_checks(record):
    """Check the post-study control matrix separately from the live decision data."""
    before = {k: reproduction(k) for k in NODES if arms(k) == BEFORE}
    after = {k: {a: sample_files(k, a) for a in AFTER} for k in NODES if arms(k) == AFTER}
    require(fingerprint([before, after]) == record["samples_sha256"], "sample inputs changed")
    matrix = record["sample_outcomes"]
    require(set(matrix) == set(after), "missing sample case")
    for group in matrix.values():
        require(set(group) == set(VARIANTS), "missing sample control")
        for variant, outcomes in group.items():
            expected = {
                "narrow": "failure" if variant == "blank" else "pass",
                "missing_module": "startup",
                "edge": "pass" if variant in ("reference", "complete") else "failure",
            }
            require(outcomes == expected, "unexpected sample behavior")
    return matrix


def validate(data, protocol):
    plan = list(schedule())
    limits = protocol["limits"]
    require(len(data) == len(set(plan)) == len(plan) == limits["count"] == 40, "wrong slot count")
    require(fingerprint(plan) == protocol["order_sha256"], "changed order")
    limits_expected = dict(
        input=1280000,
        output=164000,
        count=40,
        per_input=32000,
        per_output=4096,
        full_runs=0,
        execute=False,
        retries=0,
    )
    require(limits == limits_expected and protocol["model"] == "deepseek-flash", "unexpected scope")
    require(protocol["reasoning_effort"] == "medium" and protocol["thinking"] == "enabled", "reasoning")
    observed = Counter()
    size = {}
    for i, (t, (k, rep, arm)) in enumerate(zip(data, plan), 1):
        require((t["ordinal"], t["case"], t["rep"], t["arm"]) == (str(i), k, str(rep), arm), "slot")
        require({f: t[f] for f in ("context", "wire_sha256")} == protocol["requests"][k][arm], "digest")
        n = int(t["bytes"])
        require(0 < n == size.setdefault((k, arm), n) <= limits["per_input"] - 1024, "wire size")
        require(int(t["elapsed_ms"]) >= 0, "negative duration")
        if t["status"] != "ok":
            require(t["status"] == "SSLEOFError", "unexpected transport outcome")
            require(
                all(t[f] == "" for f in (*FLAGS, "intent", "calls", "input", "cached", "output")),
                "missing response counted",
            )
            observed["missing"] += 1
            continue
        for f in ("input", "output", "cached", "calls"):
            observed[f] += int(t[f])
        require(0 <= int(t["cached"]) <= int(t["input"]) <= limits["per_input"], "input usage")
        require(0 <= int(t["output"]) <= limits["per_output"], "output usage")
        require(all(t[f] in ("0", "1") for f in FLAGS) and int(t["calls"]) >= 0, "invalid field")
        intent = t["intent"]
        require(intent in (*VALID, "invalid", "incomplete"), "unknown intent")
        if intent in VALID and intent != "answer":
            hint = next((f for f in INTENTS if t[f] == "1"), "other")
            require(int(t["calls"]) > 0 and hint == intent, "inconsistent proposal")
        else:
            require(not any(t[f] == "1" for f in FLAGS), "proposal flags without a valid batch")
            require(intent != "answer" or t["calls"] == "0", "answer with calls")
        require(t["target"] == "0" or t["write"] == "1", "target without write")
        require(t["marker"] == "0" or (arm in AFTER and t["target"] == "1"), "unexpected marker")
    for f in ("input", "output"):
        reserved = observed[f] + limits["per_" + f] * observed["missing"]
        require(reserved <= limits[f], "usage plus unreported slots exceeds authorization")
        observed["reserved_" + f] = reserved
    return dict(observed, slots=len(data), elapsed_ms=total(data, "elapsed_ms"))


def summarize(group):
    result = dict(n=len(group), intent=Counter(t["intent"] for t in group))
    for f in (*FLAGS, "input", "output", "cached", "calls"):
        result[f] = total(group, f)
    return result


def paired(data):
    """Match all arms within one case and repeat. Never pair across gaps."""
    blocks = defaultdict(dict)
    for t in data:
        if t["status"] == "ok" and t["intent"] in VALID:
            key = (t["case"], t["rep"])
            require(t["arm"] in arms(t["case"]) and t["arm"] not in blocks[key], "mispaired trial")
            blocks[key][t["arm"]] = t
    full = {k: v for k, v in blocks.items() if set(v) == set(arms(k[0]))}

    def by_arm(items):
        return {a: summarize([v[a] for v in items if a in v]) for a in BEFORE + AFTER}

    def contrast(a, b):
        # Counts for b minus a. Repetitions share a task and are not independent tasks.
        changes = [int(v[b]["target"]) - int(v[a]["target"]) for v in full.values() if a in v]
        return dict(increase=changes.count(1), same=changes.count(0), decrease=changes.count(-1))

    raw = by_arm(blocks.values())
    slots = Counter(t["arm"] for t in data)
    # Logical bounds if every missing response did or did not contain a target hint.
    # These are not statistical confidence intervals.
    bounds = {a: [t["target"], t["target"] + slots[a] - t["n"]] for a, t in raw.items()}
    return dict(
        raw=raw,
        target_bounds=bounds,
        matched=by_arm(full.values()),
        by_case={
            k: {a: summarize([v[a] for (case, _), v in full.items() if case == k]) for a in arms(k)}
            for k in NODES
        },
        target_changes={
            "contrast_vs_reproduce": contrast("reproduce", "contrast"),
            "failure_vs_pass": contrast("pass", "failure"),
            "failure_vs_startup": contrast("startup", "failure"),
        },
    )


def rebuild(inputs, protocol, record):
    observations = json.loads((ROOT / "observations.json").read_bytes())
    for k, h in histories(inputs):
        for a, view in views(k, h, observations[k]).items():
            expected = dict(context=fingerprint(view), wire_sha256=request_digest("flash_full", view))
            require(expected == protocol["requests"][k][a], f"{k} {a} request changed")
        source = (inputs / k / "source.py").read_bytes().decode("utf-8")
        for v in ("partial", "complete"):
            patch = control_patch(k, source, complete=v == "complete")
            require(hashlib.sha256(patch.encode()).hexdigest() == record["controls"][k][v], "control patch")


def audit(inputs=None):
    record = json.loads((ROOT / "record.json").read_bytes())
    protocol = json.loads((ROOT / "protocol.json").read_bytes())
    manifests = (
        (ROOT, record, {"protocol.json", "probes.csv"}),
        (
            HERE,
            protocol,
            {
                "experiment.py",
                "rebuild.py",
                "edge_checks.py",
                "study.json",
                "evidence/observations.json",
                "evidence/calibration.csv",
            },
        ),
    )
    for folder, locked, expected in manifests:
        require(set(locked["sha256"]) == expected, "incomplete digest list")
        for name, digest in locked["sha256"].items():
            path = (folder / name).resolve()
            require(
                path.is_relative_to(folder) and hashlib.sha256(path.read_bytes()).hexdigest() == digest,
                name,
            )
    study()
    prior = json.loads((HERE / "study.json").read_bytes())
    require(protocol["binary"] == prior["builds"]["repeat"], "unexpected CLI build")
    if inputs is not None:
        rebuild(inputs, protocol, record)
    trials = rows("evidence/probes")
    return dict(
        calibration=calibration(rows("evidence/calibration")),
        samples=replay_checks(record),
        usage=validate(trials, protocol),
        **paired(trials),
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--inputs", type=Path, help="also reconstruct 10 requests and 8 control patches")
    print(json.dumps(audit(parser.parse_args().inputs), indent=2))
