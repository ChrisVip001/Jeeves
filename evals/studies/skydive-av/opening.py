"""Paired first-decision diagnostic on public menus. No game score."""
import argparse
from pathlib import Path
import json
from statistics import median

import results as audit

ARMS = ("before", "after")


def plan(count, settle=False):
    if not 1 <= count <= len(audit.arena.GAMES):
        raise ValueError("Use a prefix of the public suite")
    for index, game in enumerate(audit.arena.GAMES[:count]):
        order = ("settle",) if settle else ARMS[::1 if index % 2 == 0 else -1]
        for arm in order:
            yield game, arm


def run(args):
    import tournament
    if tournament.GAMES != audit.arena.GAMES:
        raise ValueError("Menu order changed")
    if not all([args.settle or (args.before and args.after), args.mini, args.ledger, args.approved]):
        raise ValueError("Need binaries, Mini archive, ledger and explicit allowance")
    if not args.ledger.is_absolute() or not args.ledger.is_file():
        raise ValueError("Use the existing shared counter")
    jobs = list(plan(args.count, bool(args.settle)))
    if int(args.ledger.read_text()) + 2 * len(jobs) > args.approved or args.approved > 1500:
        raise ValueError("Cannot cover each pair within the approved ceiling")
    if args.settle:
        original = report(args.root, args.count)
        verify_sources(original["build"]["before"], tournament.build_ids(args.settle, args.mini))
    for game, arm in jobs:
        job = argparse.Namespace(
            binary=getattr(args, arm), output=args.root / ("opening-" + arm),
            approved=args.approved, ledger=args.ledger, mini=args.mini, model="gpt-6.1-terra",
            only=[game], live=True, opening=True, calibrate=True, probes=False,
            preconnect=True, retry_empty=False)
        planned = list(tournament.plan(job))
        if len(planned) != 1 or planned[0][1]["limit"] != 2 or not planned[0][1].get("opening"):
            raise ValueError("This runner has no first-decision mode")
        tournament.run(job)


def trial(path, build, game):
    spec = audit.arena.load(path / "spec.json")
    trial = audit.arena.load(path / "trial.json")
    if not (spec["hashes"] == build and spec["limit"] == 2 and spec["game"] == game
            and spec["arm"] == "jeeves" and spec["opening"] and spec["preconnect"]
            and spec["calibrate"] and trial["stage"] == "calibration"
            and trial["model"] == spec["model"] == "gpt-6.1-terra"):
        raise ValueError("Not an isolated first-decision trial")
    admissions = audit.arena.records(path, "ADMIT")
    decisions = audit.arena.records(path, "DECISION")
    if not (0 < len(admissions) <= 2 and len(decisions) <= 1
            and sum(x["bytes"] > 0 for x in admissions) <= 1):
        raise ValueError("Unexpected request count")
    calls = audit.arena.records(path, "OPENING")
    actions = [a for a in trial["actions"] if "end" in a and "error" not in a]
    click = actions and actions[0]["verb"] == "click"
    success = bool(click and trial["started_from_menu"])
    first = actions[0]["t"] if success else None
    return dict(game=game, first_wire=admissions[0]["n"], last_wire=admissions[-1]["n"],
                attempts=len(admissions), responses=len(decisions), success=success,
                ready_to_input_ms=first, grant_to_input_ms=trial["grant_to_ready_ms"] + first if success else None,
                decision_ms=decisions[0]["ms"] if decisions else None, inputs=len(actions),
                shape=calls[0] if calls else None, prompt_sha=trial["prompt_sha"],
                context={k: trial[k] for k in ("chromium", "model", "language", "resolution", "asr", "vad", "interval_ms")})


def verify_sources(a, b):
    if dict(a, rust=None, adapter=None) != dict(b, rust=None, adapter=None):
        raise ValueError("Different player environment")


def report(root, count, include_settle=False):
    arms = ARMS + (("settle",) if include_settle else ())
    builds = {a: audit.arena.load(root / ("opening-" + a) / "build.json") for a in arms}
    left, right = (dict(builds[a], rust=None) for a in ARMS)
    if left != right:
        raise ValueError("Different browser or input sources")
    jobs = list(plan(count))
    if include_settle:
        verify_sources(left, builds["settle"])
        jobs.extend(plan(count, True))
    runs = {a: [] for a in arms}
    last = None
    for game, arm in jobs:
        path = root / ("opening-" + arm) / (game + "-jeeves")
        row = trial(path, builds[arm], game)
        if last is not None and row["first_wire"] != last + 1:
            raise ValueError("Reordered or missing attempts")
        last = row["last_wire"]
        runs[arm].append(row)
    for before, *others in zip(*runs.values(), strict=True):
        if any(before[k] != other[k] for other in others for k in ("game", "prompt_sha", "context")):
            raise ValueError("Mismatched conditions")
    summary = {}
    for arm, trials in runs.items():
        stats = dict(started=sum(x["success"] for x in trials),
                     decisions=sum(x["responses"] for x in trials),
                     attempts=sum(x["attempts"] for x in trials))
        for key in ("decision_ms", "ready_to_input_ms", "grant_to_input_ms"):
            values = [x[key] for x in trials if x[key] is not None]
            stats[key] = dict(n=len(values), p50=median(values) if values else None)
        summary[arm] = stats
    return dict(pairs=count, summary=summary, build=builds, trials=runs)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("--count", type=int, default=13)
    parser.add_argument("--settle", type=Path, help="Test final wait support after both paired versions.")
    parser.add_argument("--include-settle", action="store_true", help="Include the separate wait test in a report.")
    for flag in ("before", "after", "mini", "ledger"):
        parser.add_argument("--" + flag, type=Path)
    parser.add_argument("--approved", type=int)
    parser.add_argument("--out", type=Path)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--live", action="store_true")
    mode.add_argument("--report", action="store_true")
    opt = parser.parse_args()
    if opt.live:
        run(opt)
    if opt.live or opt.report:
        data = report(opt.root, opt.count, bool(opt.settle) or opt.include_settle)
        if opt.out:
            opt.out.write_text(json.dumps(data, indent=2) + "\n")
        print(json.dumps(data["summary"], indent=2))
    else:
        jobs = list(plan(opt.count, bool(opt.settle)))
        print("Public menu diagnostics", jobs, "max attempts", 2 * len(jobs))
