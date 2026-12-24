"""Pair two signed fixtures on the same spoken edit. Dry-run unless --live."""
import argparse
from contextlib import contextmanager
import fcntl
import json
import os
from pathlib import Path
from statistics import median
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "desktop"))
from compare import ROOT, TEST, cases, digest
from native_smoke import idle, render_weekday

FIXTURE = ROOT / "target/desktop-fixture"
HELPER = FIXTURE / "JeevesControl.app"
EXEC = "Contents/MacOS/JeevesControl"


def plan(field=False):
    names = [f"voice-{i}-quick" for i in range(6)]
    for i, (_, spec) in enumerate(cases("response", names)):
        for arm in (("before", "after") if i % 2 == 0 else ("after", "before")):
            active = dict(spec, arm="field") if field and arm == "after" else spec
            yield f"voice-{i}-{arm}", arm, active


@contextmanager
def install(before):
    # Older test binaries have a fixed, workspace-relative test bundle path.
    # Move only generated fixtures, retaining the installed Dock app untouched.
    if before is None:
        yield
        return
    with tempfile.TemporaryDirectory(dir=FIXTURE) as tmp:
        staged = Path(tmp) / "before.app"
        subprocess.run(["cp", "-cR", before, staged], check=True)
        # Store outside the temporary directory, including on restore errors.
        saved = FIXTURE / "saved-control.app"
        if saved.exists() or HELPER.is_symlink():
            raise RuntimeError("Check the generated test bundle")
        # The Rust writer uses advisory locks. A zero-byte lock file can
        # legitimately remain after a previous test has finished.
        with (FIXTURE / "smoke.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            HELPER.rename(saved)
            try:
                staged.rename(HELPER)
            except BaseException:
                saved.rename(HELPER)
                raise
        try:
            yield
        finally:
            with (FIXTURE / "smoke.lock").open("a") as lock:
                fcntl.flock(lock, fcntl.LOCK_EX)
                HELPER.rename(staged)
                saved.rename(HELPER)


def run(args):
    ledger = args.ledger.resolve()
    if not ledger.is_file() or not 1 <= args.limit <= 300:
        raise ValueError("Existing, explicitly authorized shared ledger required")
    args.output.mkdir(parents=True, exist_ok=False, mode=0o700)
    render_weekday(FIXTURE)
    sound = FIXTURE / "weekday.aiff"
    source = {"before": (args.before, args.old_app), "after": (args.after, HELPER)}

    def ids(binary, app):
        return dict(rust=digest(binary), helper=digest(app / EXEC), phrase=digest(sound))

    locked = {arm: ids(*pair) for arm, pair in source.items()}
    for name, arm, spec in plan(args.field):
        idle()
        if int(ledger.read_text()) + spec["limit"] > args.limit:
            raise RuntimeError("Insufficient attempts")
        binary, app = source[arm]
        destination = args.output.resolve() / name
        destination.mkdir(mode=0o700)
        path = destination / "spec.json"
        path.write_text(json.dumps(dict(spec, revision=arm, hashes=locked[arm]), indent=2))
        env = dict(os.environ, JEEVES_DESKTOP_CASE=str(path),
                   JEEVES_LIVE_DESKTOP_SESSION="default", JEEVES_LIVE_DESKTOP_MODEL="gpt-6.1-terra",
                   JEEVES_LIVE_DESKTOP_BUDGET=str(ledger), JEEVES_LIVE_DESKTOP_LIMIT=str(args.limit),
                   JEEVES_LIVE_DESKTOP_TRIAL=str(spec["limit"]))
        with install(app if arm == "before" else None), (destination / "log").open("x") as log:
            if ids(binary, HELPER) != locked[arm]:
                raise RuntimeError("Test bundle changed")
            try:
                subprocess.run([binary.resolve(), TEST, "--exact", "--ignored", "--nocapture"],
                               cwd=ROOT, env=env, stdout=log, stderr=subprocess.STDOUT, check=True)
            finally:
                (FIXTURE / "case.txt").write_text("normal")
        trial = json.loads((destination / "trial.json").read_text())
        print(name, trial["stage"], trial.get("passed"), ledger.read_text(), flush=True)
        if trial.get("failed") or trial["stage"] == "unknown":
            raise RuntimeError("Unsettled test window")


def measure(trial, log):
    rows = log.splitlines()
    def events(kind):
        return [json.loads(s.split(" ", 1)[1]) for s in rows if s.startswith(kind + " ")]
    wire, decisions = events("ADMIT"), events("DECISION")
    local = events("LOCAL_EDIT")
    if len(local) > 1:
        raise ValueError("Multiple local edits")
    ok = (trial.get("passed") and trial["sameDocument"] and trial["edits"] == 1
          and trial["sends"] == trial["denied"] == 0 and trial["field"] == "周五")
    row = dict(seed=trial["seed"], passed=bool(ok), attempts=len(wire), decisions=len(decisions),
               input=sum(x["input"] for x in decisions), output=sum(x["output"] for x in decisions))
    if not ok:
        return row
    action = next(a for a in trial["actions"] if a["status"] == "applied" and a["op"] == "type")
    s = action["spoken"]
    times = [s["end_ms"], s["transcribed_ms"], s["view_sent_ms"], s["decision_ms"],
             action["first_submitted_ms"]]
    if times != sorted(times):
        raise ValueError("Invalid clock sequence")
    row.update(zip(["asr_ms", "observe_ms", "decision_ms", "dispatch_ms"],
                   [y - x for x, y in zip(times, times[1:])]))
    row.update(total_ms=times[-1] - times[0],
               first_delta_ms=decisions[0].get("first") if decisions and not local else None)
    if local:
        row["field_ms"] = local[0]
    return row


def report(folder, field=False):
    out = {"before": [], "after": []}
    locked = {}
    for name, arm, spec in plan(field):
        d = folder / name
        saved = json.loads((d / "spec.json").read_text())
        if saved != dict(spec, revision=arm, hashes=locked.setdefault(arm, saved["hashes"])):
            raise ValueError("Settings changed")
        if locked["before"]["phrase"] != locked[arm]["phrase"]:
            raise ValueError("Different spoken inputs")
        row = measure(json.loads((d / "trial.json").read_text()), (d / "log").read_text())
        if "field_ms" in row and spec["arm"] != "field":
            raise ValueError("Unexpected on-device model")
        if row["seed"] != spec["seed"] or row["attempts"] > spec["limit"]:
            raise ValueError("Mismatched trial")
        out[arm].append(row)
    paired = [(a, b) for a, b in zip(*out.values()) if a["passed"] and b["passed"]]
    metrics = ["asr_ms", "observe_ms", "decision_ms", "dispatch_ms", "total_ms"]
    stats = {arm: {k: median(r[i][k] for r in paired) for k in metrics}
             for i, arm in enumerate(out)} if paired else {}
    return dict(pairs=len(paired), paired_medians=stats, trials=out, hashes=locked)


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("output", type=Path)
    for flag in ("before", "after", "old-app", "ledger"):
        p.add_argument("--" + flag, type=Path)
    p.add_argument("--limit", type=int)
    p.add_argument("--field", action="store_true", help="Enable optional local fill on the current build")
    mode = p.add_mutually_exclusive_group()
    mode.add_argument("--live", action="store_true")
    mode.add_argument("--report", action="store_true")
    options = p.parse_args()
    if options.live:
        if not all([options.before, options.after, options.old_app, options.limit, options.ledger]):
            p.error("Provide both binaries, baseline fixture, ledger and approved ceiling")
        run(options)
    if options.live or options.report:
        print(json.dumps(report(options.output, options.field), indent=2))
    else:
        print("Twelve isolated voice trials, at most", sum(s["limit"] for _, _, s in plan()), "attempts")
