"""Compare two release executables on the same task/events workload using private synthetic databases."""
import argparse
import contextlib
import hashlib
import json
from pathlib import Path
import sqlite3
import statistics
import tempfile
import time

from fixture_rpc import Rpc


@contextlib.contextmanager
def runtime(binary):
    with tempfile.TemporaryDirectory(prefix="jeeves-events-") as directory:
        with contextlib.closing(Rpc(binary.resolve(), directory)) as rpc:
            def page(params):
                return rpc.call("task/events", params)

            page({})
            with contextlib.closing(sqlite3.connect(Path(directory) / "state.db")) as db:
                db.execute("""WITH RECURSIVE events(id) AS (
                    VALUES(1) UNION ALL SELECT id+1 FROM events WHERE id<500000
                ) INSERT INTO task_events(id,task_id,seq,kind,detail,at)
                  SELECT id, CASE WHEN id%20000=0 THEN 'sparse' ELSE 'busy' END,
                         id, 'progress', 'synthetic', '2026-01-01 00:00:00' FROM events""")
                db.commit()
            yield page


def measure(before, after):
    cases = {
        "sparse": ({"taskId": "sparse", "cursor": 0}, list(range(20000, 400001, 20000))),
        "idle": ({"taskId": "idle", "cursor": 1000}, []),
        "busy": ({"taskId": "busy", "cursor": 200000}, list(range(200001, 200021))),
        "global": ({"cursor": 200000}, list(range(200001, 200021))),
    }
    for name, (params, expected) in cases.items():
        params["limit"] = 20
        reference = before(params)
        if [event["cursor"] for event in reference["events"]] != expected:
            raise AssertionError(f"Incorrect fixture result for {name}")
        timings = {"before": [], "after": []}
        for run in range(41):
            pair = [("before", before), ("after", after)]
            if run % 2:
                pair.reverse()
            for label, page in pair:
                start = time.perf_counter_ns()
                result = page(params)
                elapsed = (time.perf_counter_ns() - start) / 1e6
                if result != reference:
                    raise AssertionError(f"Different RPC response for {name} on {label}")
                if run:
                    timings[label].append(elapsed)
        metrics = {k: {"median_ms": round(statistics.median(v), 4), "p95_ms": round(sorted(v)[37], 4)}
                   for k, v in timings.items()}
        print(json.dumps({"case": name, **metrics,
                          "speedup": round(statistics.median(timings["before"]) / statistics.median(timings["after"]), 2)}))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    args = parser.parse_args()
    for exe in (args.baseline, args.candidate):
        print(f"{exe} sha256={hashlib.sha256(exe.read_bytes()).hexdigest()}", flush=True)
    with runtime(args.baseline) as baseline, runtime(args.candidate) as candidate:
        measure(baseline, candidate)
