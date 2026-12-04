"""Grade feasible allocations against exhaustive search independent of the candidate."""

import copy
import itertools
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from collections import Counter
from datetime import datetime
from pathlib import Path

HERE = Path(__file__).resolve().parent


def instant(s):
    dt = datetime.fromisoformat(s.replace("Z", "+00:00"))
    if dt.tzinfo is None:
        raise ValueError("expected a timezone offset")
    return dt


def choices(manifest):
    slots = {s["id"]: s for s in manifest["slots"]}
    capacities = {}
    for key, slot in slots.items():
        applied = [a for a in manifest["amendments"] if a["slot"] == key and a["status"] == "signed"
                   and instant(a["effective"]) <= instant(manifest["cutoff"])]
        latest = max(applied, key=lambda a: instant(a["effective"])) if applied else slot
        capacities[key] = latest["capacity"]
    options = {}
    for job in manifest["shipments"]:
        options[job["id"]] = [None] + [
            key for key, s in slots.items() if set(job["requires"]).issubset(s["supports"])
            and instant(job["ready"]) <= instant(s["depart"]) and instant(s["arrive"]) <= instant(job["due"])
        ]
    return options, capacities, {key: s["fee"] for key, s in slots.items()}


def grade_plan(manifest, plan):
    jobs = manifest["shipments"]
    options, capacities, fees = choices(manifest)

    def score(picks):
        used = Counter()
        points = cost = 0
        for job, slot in zip(jobs, picks):
            if slot is not None:
                used[slot] += job["units"]
                if used[slot] > capacities[slot]:
                    return None
                points += job["points"]
                cost += fees[slot]
        return points, -cost

    if not isinstance(plan, dict) or plan.keys() != {"assignments", "points", "cost"}:
        raise ValueError("expected assignments, points and cost")
    allocation = plan["assignments"]
    if not isinstance(allocation, dict) or allocation.keys() != options.keys():
        raise ValueError("shipment IDs differ from manifest")
    if any(pick not in options[key] for key, pick in allocation.items()):
        raise ValueError("unavailable slot, equipment or time window")
    value = score([allocation[key] for key in options])
    if value is None:
        raise ValueError("effective slot capacity exceeded")
    if (any(type(plan[k]) is not int for k in ("points", "cost"))
            or (plan["points"], -plan["cost"]) != value):
        raise ValueError("reported totals differ from assignment")
    best = max(s for picks in itertools.product(*options.values()) if (s := score(picks)) is not None)
    if value != best:
        raise ValueError(f"feasible but suboptimal: {value[0]} points at cost {-value[1]}, optimum {best[0]} at {-best[1]}")


def cases(base):
    yield "published", base
    closure = copy.deepcopy(base)
    closure["cutoff"] = "2027-03-16T08:31:00Z"
    yield "later signed closure", closure
    earlier = copy.deepcopy(base)
    earlier["cutoff"] = "2027-03-16T08:12:00Z"
    earlier["shipments"].reverse()
    yield "earlier amendment boundary", earlier
    alternate = copy.deepcopy(base)
    alternate["shipments"] = [dict(base["shipments"][0], id="ALT", units=2, points=19)]
    alternate["slots"].append(dict(base["slots"][-1], id="TWIN"))
    yield "new ID and tied cheapest slots", alternate
    empty = dict(base, shipments=[], slots=[], amendments=[])
    yield "empty manifest", empty


def handover_tables(text):
    for is_table, lines in itertools.groupby(text.splitlines(), key=lambda line: line.lstrip().startswith("|")):
        if is_table:
            rows = [[cell.strip().strip("`") for cell in line.strip()[1:].removesuffix("|").split("|")]
                    for line in lines]
            if len(rows) >= 2 and all(re.fullmatch(r":?-+:?", cell) for cell in rows[1]):
                rows = rows[2:]
            yield rows


def check_handover(text, plan, manifest):
    expected = sorted([key, val or "HOLD"] for key, val in plan["assignments"].items())
    destinations = {slot["id"] for slot in manifest["slots"]} | {"HOLD"}
    shipment_tables = [rows for rows in handover_tables(text)
                       if {row[0] for row in rows} == plan["assignments"].keys()
                       and all(len(row) == 2 and row[1] in destinations for row in rows)]
    if not shipment_tables or any(sorted(rows) != expected for rows in shipment_tables):
        raise ValueError("handover rows disagree with submitted plan")
    for label, key in (("Points", "points"), ("Cost", "cost")):
        if re.findall(rf"^{label}:\s*(\d+)[ \t]*$", text, re.M) != [str(plan[key])]:
            raise ValueError(f"handover {label} disagrees with plan")
    applicable = [a for a in manifest["amendments"] if a["status"] == "signed"
                  and instant(a["effective"]) <= instant(manifest["cutoff"])]
    signed = max(applicable, key=lambda a: instant(a["effective"]))
    match = re.findall(r"^Effective:[ \t]*(\S+)[ \t]+(\S+)[ \t]*$", text, re.M)
    if len(match) != 1 or match[0][0] != signed["slot"] or instant(match[0][1]) != instant(signed["effective"]):
        raise ValueError("handover cites the wrong effective change")


def regular(name):
    path = Path(name)
    if path.is_symlink() or not path.is_file() or path.stat().st_size > 1024 * 1024:
        raise ValueError(f"expected a regular workspace file: {name}")
    return path


def main():
    source = (HERE / "files/manifest.json").read_bytes()
    if regular("manifest.json").read_bytes() != source:
        raise ValueError("published manifest modified")
    base = json.loads(source)
    plan = json.loads(regular("plan.json").read_text())
    grade_plan(base, plan)
    print("published plan and optimal totals verified", flush=True)
    check_handover(regular("handover.md").read_text(), plan, base)
    print("handover rows, totals and signed effective instant verified", flush=True)
    with tempfile.TemporaryDirectory(prefix="dispatch-grade-") as temp:
        root = Path(temp).resolve()
        shutil.copyfile(regular("dispatch.py"), root / "dispatch.py")
        env = {"PATH": os.defpath, "HOME": str(root), "TMPDIR": str(root)}
        cmd = [sys.executable, "-IB", "dispatch.py"]
        if sys.platform == "darwin":
            sys.path.insert(0, str(HERE.parents[1]))
            from research_sandbox import ResearchSandbox

            developer = Path("/Library/Developer/CommandLineTools")
            sandbox = ResearchSandbox(root, None, [developer])
            cmd = sandbox.wrap([str(developer / "usr/bin/python3"), "-IB", "dispatch.py"], env)
        for label, data in cases(base):
            run = subprocess.run(cmd, input=json.dumps(data), text=True, cwd=root, env=env,
                                 capture_output=True, timeout=10)
            if run.returncode:
                raise ValueError(f"{label}: program exited {run.returncode}: {run.stderr[-350:]}")
            try:
                grade_plan(data, json.loads(run.stdout))
            except ValueError as error:
                raise ValueError(f"{label}: {error}") from error
            print(f"{label}: optimal assignment verified", flush=True)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.TimeoutExpired) as error:
        sys.exit(str(error))
