"""Check the public P0–P3 study against the frozen panel, without running models."""
import hashlib
import json
import subprocess
import sys
from decimal import Decimal as D
from pathlib import Path
from statistics import median

HERE = Path(__file__).resolve().parent
BASE = HERE.with_name("flash-paired-20261221")
ARM = "jeeves-after"
FOUR = ("code-01", "code-12", "code-14", "code-17")
TARGETS = {"delivered": 5, "requests": 45, "calls": 42, "tokens": 350000, "seconds": 145}


def verify():
    import csv
    def read(name, root=HERE):
        with (root / (name + ".csv")).open(encoding="utf-8-sig", newline="") as f:
            return list(csv.DictReader(f))

    def check(ok, reason):
        if not ok:
            raise ValueError(reason)

    for line in (HERE / "SHA256SUMS").read_text().splitlines():
        sha, name = line.split()
        check(sha == hashlib.sha256((HERE / name).read_bytes()).hexdigest(), name)
    subprocess.run([sys.executable, "-B", str(BASE / "verify.py"), "--compare", str(HERE)], check=True)
    protocol = json.loads((HERE / "protocol.json").read_text())
    check(protocol["actual_arms"] == [ARM], "unexpected arm")
    cases = [task["case"] for task in protocol["tasks"]]
    data = {name: read(name) for name in ("results", "requests", "actions", "steps", "timing", "decisions", "grades", "local")}
    for name, rows in data.items():
        check(all(r["case"] in cases and r.get("agent", ARM) == ARM for r in rows), name)
    for case in cases:
        def rows(name):
            return [r for r in data[name] if r["case"] == case]

        result, = rows("results")
        decision, = rows("decisions")
        limit = protocol["limits"]["input_tokens"]
        if result["stop"] == "budget_input_reserve":
            check(result["answered"] == "0" and int(result["input"]) + int(result["denied_reserve"]) > limit,
                  case + " cutoff")
        else:
            check(not result["denied_reserve"], case + " unexpected cutoff")
        grades = rows("grades")
        steps, actions = rows("steps"), rows("actions")
        check(len(actions) == int(result["calls"]), case + " tool count")
        check(sum(a["end_ms"] != "" for a in actions) == int(result["tool_ends"]), case + " receipts")
        for order, a in enumerate(actions, 1):
            check(int(a["order"]) == order and 1 <= int(a["step"]) <= len(steps), case + " order")
            if a["end_ms"]:
                check(D(a["start_ms"]) <= D(a["end_ms"]) <= 1000 * D(result["seconds"]) + 1, case + " timing")
        cumulative = 0
        for s, q, t in zip(steps, rows("requests"), rows("timing"), strict=True):
            check(cumulative + int(q["reserve"]) <= limit, case + " input reserve")
            cumulative += int(q["input"])
            check(s["n"] == q["n"] == t["n"] and s["proposed"] == q["calls"], case + " request")
            check(all(s[k] == q[k] for k in ("input", "cached", "output")), case + " usage")
            check(not s["reasoning"] or 0 <= int(s["reasoning"]) <= int(s["output"]), case + " reasoning")
            check(sum(a["step"] == s["n"] for a in actions) <= int(q["calls"]), case + " starts")
            check(0 <= D(t["headers_ms"]) <= D(t["first_byte_ms"]) <= D(t["last_byte_ms"])
                  <= 1000 * D(q["seconds"]) + 1, case + " response timing")
            g = grades[int(s["revision"])]
            check(s["revision"] == g["revision"] and
                  s["scope"] == ("candidate" if g["official"] in ("passed", "tests") else g["official"]), case + " revision")
            if g["verified"] == "True":
                check(g["target"] == "True" and g["required"] == g["regressions"] == result["required"], case + " tests")
        def first(predicate):
            return next((s["n"] for s in steps if predicate(s)), "")
        edit = first(lambda s: s["scope"] == "candidate")
        passed = first(lambda s: grades[int(s["revision"])]["verified"] == "True")
        check(edit == decision["first_edit"] and passed == decision["first_verified"], case + " first edit")
        check(decision["first_edit_verified"] == (str(edit == passed) if edit else ""), case + " edit grade")
        check(first(lambda s: int(s["anchors"]) > 0) == decision["first_related"], case + " first related")
        check(first(lambda s: int(s["anchors"]) > 0 and s["anchors"] == decision["anchors"])
              == decision["located"], case + " source overlap")
        check((grades[int(steps[-1]["revision"])]["verified"] == "True") ==
              (result["accepted"] == "1"), case + " final grade")
        if passed:
            tail = steps[int(passed):]
            check(len(tail) == int(decision["after_replies"]) and
                  sum(int(s["proposed"]) for s in tail) == int(decision["after_proposed"]) and
                  sum(int(s["input"]) + int(s["output"]) for s in tail) == int(decision["after_tokens"]), case + " post-pass")
        if case in FOUR:
            check(sorted(r["rep"] for r in rows("local")) == list("1234"), case + " local trials")
            print(case, "local median wall ms", median(D(r["wall_ms"]) for r in rows("local")))
    summary, = read("summary")
    old = [r for r in read("results", BASE) if r["agent"] == ARM]
    for k in "accepted delivered requests proposed calls input cached uncached output tokens seconds model_seconds other_seconds".split():
        check(sum(D(r[k]) for r in data["results"]) == D(summary[k]), k)
    for group, limits in [(cases, TARGETS), (FOUR, {"delivered": 4, "requests": 30, "seconds": 65})]:
        print("Fixed tasks", *group)
        for k, target in limits.items():
            prior, current = (sum(D(r[k]) for r in source if r["case"] in group) for source in (old, data["results"]))
            reached = current >= target if k == "delivered" else current <= target
            print(k, prior, "->", current, "goal", target, "met" if reached else "missed")


if __name__ == "__main__":
    verify()
