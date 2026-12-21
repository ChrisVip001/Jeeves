"""Reconcile the offline startup pairs. No model calls or workspace writes."""
import csv
import hashlib
import json
from decimal import Decimal as D
from pathlib import Path
from statistics import median

HERE = Path(__file__).resolve().parent
ARMS = ("jeeves-baseline", "jeeves-selected")
CASES = ("code-01", "code-12", "code-14", "code-17")


def verify():
    protocol = json.loads((HERE / "protocol.json").read_text())
    if hashlib.sha256((HERE / "local.csv").read_bytes()).hexdigest() != protocol["local_sha256"]:
        raise ValueError("local timing data changed")
    baseline = json.loads((HERE.parent / "flash-paired-20261221/protocol.json").read_text())
    if protocol["build_sha256"][ARMS[0]] != baseline["build_sha256"]["jeeves-after"]:
        raise ValueError("wrong baseline CLI")
    with (HERE / "local.csv").open() as f:
        runs = list(csv.DictReader(f))
    if len(runs) != 32:
        raise ValueError("expected four repetitions for both builds on all four workspaces")
    for case in CASES:
        trials = [r for r in runs if r["case"] == case]
        if len({(r["files"], r["first_request"]) for r in trials}) != 1:
            raise ValueError(f"{case} fixture or normalized request mismatch")
        for rep in range(4):
            pair = [r for r in trials if int(r["rep"]) == rep + 1]
            order = ARMS[::(-1) ** (rep + CASES.index(case))]
            if [(r["agent"], int(r["position"])) for r in pair] != list(zip(order, (1, 2))):
                raise ValueError(f"{case} invalid order for repetition {rep + 1}")
        for arm in ARMS:
            rows = [r for r in trials if r["agent"] == arm]
            for row in rows:
                pieces = [D(row[k]) for k in ("first_ms", "middle_ms", "tail_ms")]
                if min(pieces) < 0 or abs(sum(pieces) - D(row["wall_ms"])) > D("0.002"):
                    raise ValueError(f"{case} invalid duration")
            times = [median(D(r[k]) for r in rows) for k in ("first_ms", "wall_ms")]
            print(case, arm, "first request / total (ms)", *times)


if __name__ == "__main__":
    verify()
