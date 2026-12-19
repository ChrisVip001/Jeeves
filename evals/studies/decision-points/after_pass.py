"""Offline only. Compare independent grades and test summaries in validated continuations.

The three windows overlap. Costs include history and do not estimate recoverable waste.
Only autonomous calls are eligible for a summary. Setup receipts stay outside the series.
"""

from collections import Counter
import json

from post_edit_report import describe, load


def signals(steps):
    """Classify whole groups independently of grades. A successful exit alone is insufficient."""
    for i, step in enumerate(steps, 1):
        actions = step["actions"]
        if not any(a["known_test"] and a["outcome"] == "passed" for a in actions):
            continue
        following = steps[i] if i < len(steps) else None
        if not (following and following["step"] == i + 1 and following["sent"]
                and following["stage"] == "received" and following["status"] == 200):
            yield i, "unconfirmed"
        elif all(a["known_test"] and a["outcome"] == "passed" and a["ok"] and a["status"] == 0
                 and not (a["exec_demo"] or a["diagnostics"] or a["truncated"]) for a in actions):
            yield i, "clean"
        else:
            yield i, "mixed"


def analyze(run):
    """Use a verified post_edit_report-shaped record, with any arm name.

    A signal at step i can affect decisions starting at i+1. A correct seed passes at 0.
    A subsequent repair or regression remains inside the original observation window.
    """
    trace = describe(run)
    steps = run["steps"]
    hints = list(signals(steps))
    grades = [run["start"] == "complete"] + [run["grades"][s["revision"]]["verified"] for s in steps]

    def window(start):
        if start is None:
            return None
        labels = trace["decisions"][start:]
        costs = Counter()
        for label, step in zip(labels, steps[start:]):
            costs[label] += step["input"] + step["output"]
        return dict(
            step=start, verified_at_step=grades[start],
            lost_pass=any(prev and not curr for prev, curr in zip(grades[start:], grades[start + 1:])),
            next=labels[0] if labels else None, requests=len(labels),
            calls=sum(len(s["actions"]) for s in steps[start:]), tokens=sum(costs.values()),
            decisions=Counter(labels), tokens_by_decision=costs,
        )

    return dict(
        case=run["case"], start=run["start"], arm=run["arm"], signals=hints,
        delivered=trace["delivered"], final_verified=trace["final_verified"],
        after_verified=window(trace["first_pass"]),
        after_clean=window(next((i for i, kind in hints if kind == "clean"), None)),
        after_any=window(next((i for i, kind in hints if kind != "unconfirmed"), None)),
    )


def summary(runs):
    """Count each run at most once per window. Signal counts are per response group."""
    rows = [analyze(run) for run in runs]
    result = dict(runs=len(rows), signals=Counter(kind for row in rows for _, kind in row["signals"]))
    for name in ("after_verified", "after_clean", "after_any"):
        cohort = [row for row in rows if row[name] is not None]
        counts = Counter()
        costs = Counter()
        for row in cohort:
            counts.update(row[name]["decisions"])
            costs.update(row[name]["tokens_by_decision"])
        result[name] = dict(
            runs=len(cohort), verified_at_step=sum(r[name]["verified_at_step"] for r in cohort),
            lost_pass=sum(r[name]["lost_pass"] for r in cohort),
            final_verified=sum(r["final_verified"] for r in cohort), delivered=sum(r["delivered"] for r in cohort),
            next=Counter(r[name]["next"] for r in cohort if r[name]["next"] is not None),
            requests=sum(counts.values()), calls=sum(r[name]["calls"] for r in cohort),
            tokens=sum(costs.values()), decisions=counts, tokens_by_decision=costs,
        )
    return result


if __name__ == "__main__":
    history = load()
    print(json.dumps(dict(summary=summary(history), runs=[analyze(r) for r in history]), indent=2))
