"""Run bounded, paired public trials. Never retries an interrupted or failed trial."""
import argparse
import hashlib
import json
import os
import random
import subprocess
import sys
import time
from pathlib import Path

from native_smoke import idle, render_weekday

ROOT = Path(__file__).resolve().parents[2]
# A fixed ceiling per public task, identical for both arms. Short reflex
# games generally end before the cap. No charge for the setup or score UI.
CAP = dict(stop=7, that=8, studio=10, desk=9, cups=7, penguin=5, chorus=5, foley=5,
           courier=6, festival=6, duet=5, mask=5, robot=6)
APPS = ["preview"] * 4 + ["textedit"] * 3 + ["calendar"] * 3
TEST = "workbench::desktop::tests::evaluation::desktop_benchmark"


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def cases(suite, chosen):
    rng = random.Random(20261222)
    if suite == "response":
        # Latin-square order within three matched synthetic speech tasks.
        # Count each upgrade attempt too. Keep it separate from inference.
        arms = ["quick", "cold", "warm"]
        trials = {}
        for i, seed in enumerate((5018, 3868, 6798, 8548, 4128, 9588)):
            order = arms[i % 3:] + arms[:i % 3]
            for arm in order if i < 3 else reversed(order):
                trials[f"voice-{i}-{arm}"] = ("calendar", seed, arm,
                    "none" if arm == "quick" else "low", 3)
        for i, seed in enumerate((6148, 2038)):
            for effort in (("low", "none") if i == 0 else ("none", "low")):
                trials[f"form-{i}-{effort}"] = ("form", seed, "form", effort, 3)
        for i, seed in enumerate((4734, 5820, 8655, 3152, 2336, 9180)):
            app = "preview" if seed % 10 < 4 else "textedit"
            trials[f"background-{i}"] = (app, seed, "background", "low", 2 if app == "preview" else 3)
        if chosen and not set(chosen) <= trials.keys():
            raise ValueError("Unknown response trial")
        for name, (app, seed, arm, fast, cap) in trials.items():
            if not chosen or name in chosen:
                yield name, dict(suite="mac", arm=arm, seed=seed, fast=fast, app=app,
                                 limit=cap, count_handshake=True)
        return
    if suite == "arena":
        singles = [(name, {"game": name, "limit": limit}) for name, limit in CAP.items()]
    else:
        seeds = rng.sample(range(100, 1000), 30)
        singles = [(f"{app}-{i}-{r}", {"app": app, "seed": seeds[10 * r + i] * 10 + i,
                                       "limit": 1 if app == "preview" or i == 7 else 2})
                   for r in range(3) for i, app in enumerate(APPS)]
        rng.shuffle(singles)
    if chosen and not set(chosen) <= {key for key, _ in singles}:
        raise ValueError("Unknown trial name")
    for pos, (key, common) in enumerate(singles):
        if chosen and key not in chosen:
            continue
        arms = ["fixed", "adaptive"]
        if pos % 2:
            arms.reverse()
        for arm in arms:
            yield key + "-" + arm, dict(suite=suite, arm=arm, **common)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("suite", choices=["arena", "mac", "response"])
    parser.add_argument("output", type=Path)
    parser.add_argument("--arena", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--only", nargs="+")
    parser.add_argument("--count-handshake", action="store_true",
                        help="Include each upgrade attempt in the stated ceiling.")
    parser.add_argument("--onset-only", action="store_true",
                        help="Reproduce the original Arena run without the previous distinct view.")
    parser.add_argument("--live", action="store_true")
    args = parser.parse_args()
    if args.suite != "arena" and args.onset_only:
        parser.error("--onset-only applies to Arena")
    if args.suite == "arena" and not args.arena:
        parser.error("Arena requires --arena")
    binary = args.binary.resolve(strict=True)
    helper = ROOT / "target/desktop-fixture/JeevesControl.app/Contents/MacOS/JeevesControl"
    sources = [binary, helper, Path(__file__), Path(__file__).with_name("arena.py"),
               Path(__file__).with_name("sound.py"), Path(__file__).with_name("context_frames.py"),
               Path(__file__).with_name("native_smoke.py")]
    hashes = {p.name: digest(p) for p in sources}
    setup = {"hashes": hashes, "python": sys.executable}
    if args.suite == "arena":
        setup["arena"] = str(args.arena.resolve(strict=True))
        setup["arena_hash"] = digest(args.arena / "index.html")
        setup["onset_only"] = args.onset_only
    plan = list(cases(args.suite, args.only))
    if args.count_handshake:
        setup["count_handshake"] = True
    print("Planned", len(plan), "trials, ceiling", sum(s["limit"] for _, s in plan), flush=True)
    if not args.live:
        return
    budget = Path(os.environ["JEEVES_LIVE_DESKTOP_BUDGET"])
    limit = int(os.environ["JEEVES_LIVE_DESKTOP_LIMIT"])
    if (not budget.is_absolute() or not 1 <= limit <= 300 or
            os.environ.get("JEEVES_LIVE_DESKTOP_MODEL") != "gpt-6.1-terra"):
        raise ValueError("Missing explicit approval")
    if any(name.startswith("voice-") for name, _ in plan):
        directory = ROOT / "target/desktop-fixture"
        render_weekday(directory)
        sources.append(directory / "weekday.aiff")
        hashes[sources[-1].name] = digest(sources[-1])
    for name, spec in plan:
        if args.suite != "arena":
            idle()
        used = int(budget.read_text()) if budget.exists() else 0
        if used + spec["limit"] > limit:
            raise RuntimeError("Insufficient authorized attempts for this trial")
        if any(digest(p) != hashes[p.name] for p in sources):
            raise RuntimeError("Executable or adapter changed during the batch")
        directory = args.output.resolve() / name
        directory.mkdir(mode=0o700, parents=True, exist_ok=False)
        path = directory / "spec.json"
        path.write_text(json.dumps({**spec, **setup}, indent=2))
        env = dict(os.environ, JEEVES_DESKTOP_CASE=str(path),
                   JEEVES_LIVE_DESKTOP_TRIAL=str(spec["limit"]))
        print("Start", name, time.strftime("%H:%M:%S"), flush=True)
        with (directory / "log").open("w") as log:
            try:
                subprocess.run([binary, TEST, "--exact", "--ignored", "--nocapture"],
                               cwd=ROOT, env=env, stdout=log, stderr=subprocess.STDOUT, check=True)
            finally:
                if args.suite != "arena":
                    (ROOT / "target/desktop-fixture/case.txt").write_text("normal")
        report = json.loads((directory / "trial.json").read_text())
        print("End", name, report["stage"], report.get("passed", ""), "total attempts",
              budget.read_text() if budget.exists() else "0", flush=True)
        if report.get("failed") or report["stage"] == "unknown":
            raise RuntimeError("Trial stopped; inspect the local evidence before continuing")


if __name__ == "__main__":
    main()
