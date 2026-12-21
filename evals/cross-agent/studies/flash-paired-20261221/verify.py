"""Reconcile the frozen Flash study or compare one equally metered arm. Offline only."""
import argparse
import csv
import hashlib
import json
from decimal import Decimal as D
from pathlib import Path
from statistics import median

HERE = Path(__file__).resolve().parent
BASE = "jeeves-after"
PEER = "freehand"
METRICS = "accepted delivered requests proposed calls input cached uncached output tokens model_seconds other_seconds seconds".split()


def check(condition, message):
    if not condition:
        raise ValueError(message)


def read(folder, name):
    with (folder / name).open(encoding="utf-8-sig", newline="") as f:
        return list(csv.DictReader(f))


def total(rows, field):
    return sum(D(r[field]) for r in rows)


def load(folder, protocol, arm):
    """Check an arm against the same cases, CLI settings, usage and grading rules."""
    trials = [r for r in read(folder, "results.csv") if r["agent"] == arm]
    requests = [q for q in read(folder, "requests.csv") if q["agent"] == arm]
    cases = {r["case"]: r for r in trials}
    limits = protocol["limits"]
    check(len(cases) == len(trials) == len(protocol["tasks"]), f"missing or duplicate trial for {arm}")
    check(len(requests) == total(trials, "requests"), f"unaccounted requests for {arm}")
    for task in protocol["tasks"]:
        k = task["case"]
        r = cases[k]
        qs = [q for q in requests if q["case"] == k]
        check(r["instance"] == task["instance"] and int(r["required"]) == task["regression"], k)
        check(0 < len(qs) == int(r["requests"]) <= limits["requests"], k)
        for i, q in enumerate(qs, 1):
            check(int(q["n"]) == i and q["status"] == "200" and
                  (q["model"], q["thinking"], q["effort"]) ==
                  (protocol["model"], protocol["thinking"], protocol["reasoning_effort"]), k)
            check(0 <= int(q["cached"]) <= int(q["input"]) == int(q["cached"]) + int(q["uncached"]), k)
        for key in ("input", "output", "cached", "uncached"):
            check(total(qs, key) == D(r[key]), f"{k} {key}")
        check(int(r["input"]) <= limits["input_tokens"] and int(r["output"]) <= limits["output_tokens"], k)
        check(int(r["tokens"]) == int(r["input"]) + int(r["output"]), k)
        check(total(qs, "calls") == int(r["proposed"]), k)
        check(sum(int(q["calls"]) > 1 for q in qs) == int(r["multi"]), k)
        check(total(qs, "seconds") == D(r["model_seconds"]) == D(r["seconds"]) - D(r["other_seconds"]), k)
        passed = (r["grade"] == "passed" and r["target"] == "True" and r["regressions"] == r["required"]
                  and int(r["changed"]) > 0 and int(r["violations"]) == 0)
        check(int(r["accepted"]) == passed and int(r["delivered"]) == passed * int(r["answered"]), k)
    return cases, requests


def compare(base, new):
    for key in METRICS:
        old, current = (total(group.values(), key) for group in (base, new))
        print(f"{key:16} {old:>12} -> {current:>12}  {current-old:+}")
    print("Gained", [k for k in base if new[k]["delivered"] > base[k]["delivered"]])
    print("Lost  ", [k for k in base if new[k]["delivered"] < base[k]["delivered"]])


def explain(study):
    (j, jq), (f, fq) = study[BASE], study[PEER]
    common = [k for k in j if all(group[k]["delivered"] == "1" for group, _ in study.values())]
    check(common == ["code-01", "code-12", "code-14", "code-17"], "common cohort")
    volume = latency = D(0)
    for k in common:
        check(j[k]["patch_digest"] == f[k]["patch_digest"] != "", f"{k} patch mismatch")
        nj, nf = (D(r[k]["requests"]) for r in (j, f))
        tj, tf = (D(r[k]["model_seconds"]) for r in (j, f))
        volume += (nj - nf) * (tj / nj + tf / nf) / 2
        latency += (tj / nj - tf / nf) * (nj + nf) / 2
        print(k, "Jeeves minus FreeHand", *(D(j[k][m]) - D(f[k][m]) for m in
                                           ("requests", "model_seconds", "other_seconds", "seconds")))
    print(f"Model time split by task: count {volume:.3f}s, time per request {latency:.3f}s")
    connections = read(HERE, "connections.csv")
    local = read(HERE, "local.csv")
    for arm, requests in ((BASE, jq), (PEER, fq)):
        qs = [q for q in requests if q["case"] in common]
        check(all(q["same_prefix"] == "True" or q["n"] == "1" for q in qs), arm)
        setup = total([r for r in connections if r["case"] in common and r["agent"] == arm], "setup_ms")
        print(arm, "setup ms", setup, "tool reply s", total([q for q in qs if int(q["calls"])], "seconds"),
              "final s", total([q for q in qs if q["finish_reason"] == "stop"], "seconds"))
        for k in common:
            runs = [r for r in local if r["agent"] == arm and r["case"] == k]
            check(sorted(r["rep"] for r in runs) == list("1234"), k)
            print(k, "local medians (ms)", *(round(median(D(r[x]) for r in runs), 2)
                  for x in ("first_ms", "middle_ms", "tail_ms", "wall_ms", "git_ms", "git_add_ms", "git_commit_ms")))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--compare", type=Path, help="directory with protocol.json, results.csv and requests.csv")
    parser.add_argument("--arm", default=BASE)
    args = parser.parse_args()
    for line in (HERE / "SHA256SUMS").read_text().splitlines():
        digest, name = line.split()
        check(hashlib.sha256((HERE / name).read_bytes()).hexdigest() == digest, f"changed {name}")
    protocol = json.loads((HERE / "protocol.json").read_text())
    study = {}
    for row in read(HERE, "summary.csv"):
        arm = row["agent"]
        trials, qs = study[arm] = load(HERE, protocol, arm)
        check(all(total(trials.values(), m) == D(row[m]) for m in METRICS), arm)
    check(sum(len(qs) for _, qs in study.values()) == 236, "request count")
    explain(study)
    if args.compare:
        other = json.loads((args.compare / "protocol.json").read_text())
        for key in ("tasks", "provider", "model", "thinking", "reasoning_effort", "limits", "entry", "trials_per_case_per_product"):
            check(other[key] == protocol[key], f"incompatible {key}")
        compare(study[BASE][0], load(args.compare, protocol, args.arm)[0])


if __name__ == "__main__":
    main()
