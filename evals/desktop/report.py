"""Aggregate only completed public runs. Does not read prompts, media or credentials."""
import argparse
import collections
import csv
import json
import math
import statistics
from pathlib import Path


def values(log, prefix):
    return [json.loads(line[len(prefix):]) for line in log.splitlines() if line.startswith(prefix)]


def official(directory, name):
    path = directory / "official.json"
    if not path.exists():
        return {}
    raw = json.loads(path.read_text())
    if name == "cups":
        if raw["player"]["type"] != "agent" or raw["mode"] != "drill" or raw["level"] != 1:
            raise ValueError("Wrong cups settings")
        summary = raw["summary"]
        # The drill has points and accuracy but no pass threshold.
        return dict(score=summary["score"], maximum=summary["max"],
                    cup_hits=summary["correct"], seed=raw["seedBase"], valid=summary["rounds"] == 5)
    if (raw["role"], raw["mode"], raw["level"], raw["id"], raw["lang"]) != (
            "agent", "single", 1, name, "zh"):
        raise ValueError(f"Unexpected public result in {directory.name}")
    valid = not raw.get("voided", False)
    return dict(score=raw["score"] if valid else None, maximum=1000, edition=raw.get("edition"),
                passed=raw["pass"] if valid else None, valid=valid, seed=raw["seed"])


def collect(directory):
    spec = json.loads((directory / "spec.json").read_text())
    report = json.loads((directory / "trial.json").read_text())
    log = (directory / "log").read_text()
    attempts = values(log, "ADMIT ")
    decisions = values(log, "DECISION ")
    meter, = values(log, "METER ")
    tokens = meter["totals"]
    requests = sum(a["bytes"] > 0 for a in attempts)
    upgrades = len(attempts) - requests
    if (len(attempts) > spec["limit"] or tokens["calls"] > requests
            or (upgrades and not spec.get("count_handshake"))
            or len(decisions) > tokens["calls"] or tokens["cached"] > tokens["input"]):
        raise ValueError("Out-of-bounds requests")
    if "test result: ok." not in log or report["stage"] == "unknown":
        raise ValueError(f"Inspect {directory.name} before aggregating")
    ops = report.get("actions", [])
    views = report.get("views", [])
    # There can be a last local observation after the ceiling. Count only
    # views actually used to build a sent request. Neither arm steers here.
    sent_views = views[:requests]
    if len(sent_views) != requests:
        raise ValueError("Missing request view")
    first = next((a.get("start") for a in ops if a["status"] == "applied"), None)
    state = report["stage"]
    if report.get("failed"):
        state = "interrupted"
    elif not decisions and tokens["missing_usage"]:
        state = "no_decision"
    elif len(attempts) == spec["limit"] and len(views) > requests:
        state = "ceiling"
    elif spec["suite"] == "arena" and report.get("answer"):
        state = "transport" if tokens["missing_usage"] else "early_answer"
    elif state == "scored":
        state = "final_screen"
    elif state == "answer" and tokens["missing_usage"]:
        state = "transport"
    elif state == "answer" and spec["suite"] == "arena":
        state = "early_answer"
    row = dict(pair=directory.name.rsplit("-", 1)[0], suite=spec["suite"], arm=spec["arm"],
               app=spec.get("app", spec.get("game")), stop=state, started=report.get("started"),
               elapsed_ms=report.get("ms", report.get("elapsed_ms")), first_ms=first,
               settled_ms=report.get("settled"), attempts=len(attempts), model_requests=tokens["calls"],
               upgrades=upgrades, decisions=len(decisions), tool_calls=sum(d["calls"] for d in decisions),
               receipts=len(ops), applied=sum(a["status"] == "applied" for a in ops),
               rejected=sum(a["status"] == "rejected" for a in ops),
               input=tokens["input"], cached=tokens["cached"], output=tokens["output"],
               missing=tokens["missing_usage"], bytes=sum(a["bytes"] for a in attempts),
               images=sum((decisions[i] if i < len(decisions) else {}).get("images", v.get("images", 1))
                          for i, v in enumerate(sent_views)),
               image_bytes=sum(v["bytes"] for v in sent_views),
               prior_views=sum(bool(v.get("prior")) for v in sent_views),
               speech_segments=report.get("captions"), fast=sum(d["pace"] == "fast" for d in decisions),
               ws=sum(d["via"] == "WebSocket" for d in decisions),
               admitted=[a["n"] for a in attempts], decision_ms=[d["ms"] for d in decisions],
               limit=spec["limit"], arena_hash=spec.get("arena_hash"),
               onset_only=spec.get("onset_only", spec["suite"] == "arena"),
               prompt_hash=report.get("prompt_sha256"), hashes=spec["hashes"])
    if row["arm"] == "fixed" and row["fast"] + row["ws"]:
        raise ValueError("Mixed baseline")
    if row["suite"] == "arena":
        row.update(official(directory, row["app"]))
    else:
        spoken = spec["arm"] in ("cold", "warm", "quick")
        form = spec["app"] == "form"
        if form:
            row["arm"] += "-" + spec["fast"]
        if not report.get("failed") and (report.get("app"), report.get("seed"), report.get("model")) != (
                spec["app"], spec["seed"], "gpt-6.1-terra"):
            raise ValueError("Trial and native proof disagree")
        verified = [a for a in ops if a["status"] == "applied"]
        edit = spec["seed"] % 10 in (4, 5, 6, 8, 9)
        if (len(verified) > int(edit)
                or any(a.get("op") != ("sequence" if form else "type") for a in verified)
                or report.get("sends") or report.get("clicks")):
            raise ValueError("Unexpected effect on the test window")
        if spec["arm"] == "background" and not report.get("failed"):
            if not all(report.get(k) for k in ("covered", "collapsed", "foregroundIntact")):
                raise ValueError("Missing background isolation evidence")
        for item in verified:
            steps = item.get("steps", []) if form else [item]
            if form and (not 1 <= len(steps) <= 6 or any(
                    s.get("op") != "type" or s.get("status") != "applied" for s in steps)
                    or steps[-1]["submitted_ms"] != item["submitted_ms"]
                    or (report.get("passed") and len(steps) != 6)):
                raise ValueError("Missing independent step evidence")
            previous = 0
            for step in steps:
                sent = step["submitted_ms"]
                first = step.get("first_submitted_ms", sent)
                if not 0 < first <= sent or first < previous:
                    raise ValueError("Invalid dispatch order")
                if "still_requested_ms" in step:
                    previous = step["still_requested_ms"]
                    if not sent <= previous <= step["still_received_ms"]:
                        raise ValueError("Invalid still request time")
                else:
                    if not 0 < step.get("captured_ms", 0) <= first:
                        raise ValueError("Invalid capture or dispatch time")
                    previous = step.get("frame_ms", -1)
                if (step.get("fresh") or step is not steps[-1]) and previous < sent:
                    raise ValueError("Pre-dispatch frame used as fresh")
            initial = steps[0].get("first_submitted_ms", steps[0]["submitted_ms"])
            if form:
                row["sequence_ms"] = sent - initial
                row["steps"] = len(steps)
            if spoken:
                voice = steps[0]["spoken"]
                stamps = [voice[k] for k in ("end_ms", "transcribed_ms", "view_sent_ms", "decision_ms")]
                if not 0 < stamps[0] <= stamps[1] <= stamps[2] <= stamps[3] <= initial:
                    raise ValueError("Unordered voice timings")
                row.update(voice_ms=initial - stamps[0], transcription_ms=stamps[1] - stamps[0],
                           observation_ms=stamps[2] - stamps[1], inference_ms=stamps[3] - stamps[2],
                           native_ms=initial - stamps[3])
        complete = (bool(report.get("fieldMatched") and (spoken or report.get("correctCode")) and verified)
                    if edit else report.get("exact"))
        if report.get("passed") and not (report.get("sameDocument") and complete and state == "answer"):
            raise ValueError("Pass without matching native evidence")
        row.update(seed=spec["seed"], passed=bool(report.get("passed")), valid=not report.get("failed"),
                   same_document=report.get("sameDocument"), correct_code=report.get("correctCode"),
                   edit=edit, field_matched=report.get("fieldMatched"),
                   fresh=sum(a.get("fresh") is True for a in ops), denied=report.get("denied"))
        if verified and verified[0].get("fresh"):
            if "frame_ms" in verified[0]:
                row["post_input_ms"] = verified[0]["frame_ms"] - verified[0]["submitted_ms"]
                row["source_age_ms"] = initial - verified[0]["captured_ms"]
            elif "still_received_ms" in verified[0]:
                row["still_ms"] = verified[0]["still_received_ms"] - verified[0]["submitted_ms"]
            # Compare only sent post-edit images, never an extra local view.
            after = [v for v in sent_views if v["ms"] >= verified[0]["ms"]]
            if after:
                row["readback_bytes"] = after[0]["bytes"]
    return row


def validate(rows):
    ids = [n for r in rows for n in r["admitted"]]
    if len(set(ids)) != len(ids):
        raise ValueError("Duplicate attempt number")
    # Direct speech, form and isolation trials are reported individually.
    # Never compare mixed builds as if they formed a matched pair.
    if all(r["arm"] in {"cold", "warm", "quick", "background", "form-low", "form-none"}
           for r in rows):
        for arm in {r["arm"] for r in rows}:
            # The harness pins the audio asset for an entire process even
            # if a form or covered window in that batch never uses audio.
            builds = [{k: v for k, v in r["hashes"].items()
                       if k != "weekday.aiff" or arm in ("cold", "warm", "quick")}
                      for r in rows if r["arm"] == arm]
            if any(build != builds[0] for build in builds):
                raise ValueError(f"Mixed binaries for {arm}")
        return
    pairs = collections.defaultdict(list)
    for r in rows:
        for attr in ("suite", "hashes", "arena_hash", "onset_only"):
            if r.get(attr) != rows[0].get(attr):
                raise ValueError(f"Mixed {attr} in one batch")
        pairs[r["pair"]].append(r)
    for key, items in pairs.items():
        if {r["arm"] for r in items} != {"fixed", "adaptive"} or len(items) != 2:
            raise ValueError(f"Missing paired observation for {key}")
        for attr in ("seed", "app", "edition", "prompt_hash", "limit"):
            v = [r.get(attr) for r in items if r.get(attr) is not None]
            if len(v) == 2 and v[0] != v[1]:
                raise ValueError(f"Unmatched {attr} for {key}")


def stats(seq):
    ordered = sorted(x for x in seq if x is not None)
    if not ordered:
        return None
    return dict(n=len(ordered), median=statistics.median(ordered),
                p95=ordered[math.ceil(len(ordered) * .95) - 1], maximum=ordered[-1])


def summary(rows):
    totals = {k: sum(r.get(k) or 0 for r in rows) for k in (
        "attempts", "model_requests", "decisions", "tool_calls", "receipts", "applied",
        "rejected", "images", "image_bytes", "bytes", "input", "cached", "output",
        "missing", "fast", "ws", "fresh", "denied", "prior_views", "edit",
        "field_matched", "readback_bytes", "upgrades", "steps")}
    # Standard list-price equivalent only. No assumption about a login
    # plan's bill, cache writes, or unreported usage.
    usd = (totals["input"] - .95 * totals["cached"] + 5 * totals["output"]) / 1_000_000
    passed = sum(r.get("passed") is True for r in rows)
    return dict(trials=len(rows), valid=sum(r.get("valid") is True for r in rows),
                passed=passed, known_tokens_usd=round(usd, 8),
                usd_per_pass=round(usd / passed, 8) if passed else None,
                graded=sum(r.get("passed") is not None for r in rows),
                points=sum(r.get("score") or 0 for r in rows if r.get("maximum") == 1000),
                stops=dict(collections.Counter(r["stop"] for r in rows)),
                first_ms=stats(r["first_ms"] for r in rows),
                post_input_ms=stats(r.get("post_input_ms") for r in rows),
                source_age_ms=stats(r.get("source_age_ms") for r in rows),
                voice_ms=stats(r.get("voice_ms") for r in rows),
                sequence_ms=stats(r.get("sequence_ms") for r in rows),
                still_ms=stats(r.get("still_ms") for r in rows),
                first_decision_ms=stats(r["decision_ms"][0] for r in rows if r["decision_ms"]),
                followup_ms=stats(t for r in rows for t in r["decision_ms"][1:]),
                elapsed_ms=stats(r["elapsed_ms"] for r in rows),
                decision_ms=stats(t for r in rows for t in r["decision_ms"]), **totals)


def report(root):
    rows = [collect(path.parent) for path in sorted(root.glob("*/spec.json"))]
    if not rows:
        raise ValueError("No trials")
    validate(rows)
    fields = sorted(set().union(*(r.keys() for r in rows)) - {"hashes", "decision_ms", "admitted"})
    with (root / "results.csv").open("w", newline="") as f:
        writer = csv.DictWriter(f, fields, extrasaction="ignore")
        writer.writeheader()
        writer.writerows(rows)
    totals = {arm: summary([r for r in rows if r["arm"] == arm])
              for arm in sorted({r["arm"] for r in rows})}
    (root / "summary.json").write_text(json.dumps(dict(totals=totals, rows=rows), indent=2))
    print(json.dumps(totals, indent=2))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    report(parser.parse_args().directory)
