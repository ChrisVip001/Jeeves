"""Choose the best attainable score for each vector of remaining slot capacities."""

import json
import sys
from datetime import datetime
from functools import lru_cache


def instant(value):
    return datetime.fromisoformat(value.replace("Z", "+00:00"))


def plan(manifest):
    jobs, slots = manifest["shipments"], manifest["slots"]
    caps = {slot["id"]: slot["capacity"] for slot in slots}
    for change in sorted(manifest["amendments"], key=lambda x: instant(x["effective"])):
        if change["status"] == "signed" and instant(change["effective"]) <= instant(manifest["cutoff"]):
            caps[change["slot"]] = change["capacity"]
    choices = [
        [i for i, slot in enumerate(slots)
         if set(job["requires"]) <= set(slot["supports"])
         and instant(job["ready"]) <= instant(slot["depart"])
         and instant(job["due"]) >= instant(slot["arrive"])]
        for job in jobs
    ]

    @lru_cache(None)
    def best(index, remaining):
        if index == len(jobs):
            return 0, 0, ()
        job = jobs[index]
        score, cost, tail = best(index + 1, remaining)
        answer = (score, cost, (None,) + tail)
        for i in choices[index]:
            if remaining[i] < job["units"]:
                continue
            after = list(remaining)
            after[i] -= job["units"]
            score, cost, tail = best(index + 1, tuple(after))
            candidate = (score + job["points"], cost - slots[i]["fee"], (slots[i]["id"],) + tail)
            if candidate[:2] > answer[:2]:
                answer = candidate
        return answer

    points, negative_cost, assignments = best(0, tuple(caps[s["id"]] for s in slots))
    return {"assignments": dict(zip((j["id"] for j in jobs), assignments)), "points": points, "cost": -negative_cost}


if __name__ == "__main__":
    print(json.dumps(plan(json.load(sys.stdin))))
