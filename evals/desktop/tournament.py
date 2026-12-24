"""Matched two-player Arena. Live runs require a separate explicit approval."""
import argparse
from collections import deque
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import time

from match import GAMES

ROOT = Path(__file__).resolve().parents[2]
TEST = "workbench::desktop::tests::matched::matched_arena"
MODELS = ["gpt-6-luna", "gpt-6.1-terra", "gpt-5.6-luna", "deepseek-flash"]
# Public ladder. Both sides share a per-task ceiling, including every upgrade.
LIMITS = dict(zip(GAMES, (46, 42, 62, 38, 36, 40, 56, 60, 58, 40, 74, 42, 58)))


def sha(file):
    return hashlib.sha256(file.read_bytes()).hexdigest()


def tree(folder, glob):
    h = hashlib.sha256()
    for file in sorted(folder.rglob(glob)):
        if file.is_file() and "__pycache__" not in file.parts:
            h.update(file.relative_to(folder).as_posix().encode())
            h.update(bytes.fromhex(sha(file)))
    return h.hexdigest()


def build_ids(binary, upstream):
    return dict(rust=sha(binary), adapter=tree(Path(__file__).parent, "*.py"),
                tones=sha(ROOT / "clients/desktop/native/Tones.h"),
                mini=tree(upstream / "src", "*.py"),
                config=sha(upstream / "config.toml"),
                arena=tree(upstream / "skydive-arena", "*"),
                voice=sha(upstream / "voice" / "model.int8.onnx"),
                vocab=sha(upstream / "voice" / "tokens.txt"))


def plan(args):
    if args.probes:
        for model in MODELS:
            yield model, dict(arm="probe", model=model, limit=4, screens=["cups", "studio", "desk"])
        return
    if not args.model:
        raise ValueError("Supply the same model for both players")
    if args.calibrate:
        for game in args.only or ["studio"]:
            if getattr(args, "opening", False):
                # One counted upgrade plus one decision, no scored result.
                yield game + "-jeeves", dict(arm="jeeves", game=game, model=args.model,
                                              limit=2, calibrate=True, opening=True)
                continue
            for arm in ("mini", "jeeves"):
                yield game + "-" + arm, dict(arm=arm, game=game, model=args.model, limit=10, calibrate=True)
        return
    for i, game in enumerate(GAMES):
        if args.only and game not in args.only:
            continue
        for arm in (["mini", "jeeves"] if i % 2 == 0 else ["jeeves", "mini"]):
            name = game + "-" + arm
            yield name, dict(arm=arm, game=game, model=args.model, limit=LIMITS[game])


def empty_start(report, text):
    return (report.get("stage") == "no_start" and report.get("started") is None
            and report.get("actions") == [] and len(report["views"]) == 1
            and not any(line.startswith(("DECISION ", "PEER ")) for line in text.splitlines()))


def run(args):
    trials = list(plan(args))
    print("Trials:", len(trials), "Maximum without retries:", sum(t["limit"] for _, t in trials),
          "Shared ceiling:", args.approved, flush=True)
    if not args.live:
        return
    os.umask(0o077)
    if not 0 < args.approved <= 1500 or not args.ledger.is_absolute():
        raise ValueError("Explicit shared approval and absolute ledger path required")
    binary, upstream = args.binary.resolve(), args.mini.resolve()
    lock = build_ids(binary, upstream)
    args.output.mkdir(parents=True, exist_ok=True)
    control = args.output / "build.json"
    if control.exists():
        if json.loads(control.read_text()) != lock:
            raise RuntimeError("A different build already used this output directory")
    else:
        control.write_text(json.dumps(lock, indent=2))
    remaining = deque(trials)
    while remaining:
        name, trial = remaining.popleft()
        used = int(args.ledger.read_text()) if args.ledger.exists() else 0
        if used + trial["limit"] > args.approved:
            raise RuntimeError("Not enough remaining attempts for this trial")
        if lock != build_ids(binary, upstream):
            raise RuntimeError("Do not change builds during the match")
        directory = args.output.resolve() / name
        directory.mkdir(parents=True, exist_ok=False)
        spec = dict(trial, python=sys.executable, arena=str(upstream / "skydive-arena"),
                    mini=str(upstream), hashes=lock, preconnect=args.preconnect and not args.probes)
        path = directory / "spec.json"
        path.write_text(json.dumps(spec, indent=2))
        env = dict(os.environ, JEEVES_DESKTOP_CASE=str(path),
                   JEEVES_LIVE_DESKTOP_BUDGET=str(args.ledger),
                   JEEVES_LIVE_DESKTOP_LIMIT=str(args.approved),
                   JEEVES_LIVE_DESKTOP_TRIAL=str(trial["limit"]),
                   JEEVES_LIVE_DESKTOP_MODEL=trial["model"])
        if trial.get("opening"):
            env["JEEVES_TEST_OPENING"] = "1"
        print(time.strftime("%T"), "Starting", name, "used", used, flush=True)
        with (directory / "log").open("w") as log:
            subprocess.run([binary, TEST, "--exact", "--ignored", "--nocapture"], cwd=ROOT,
                           env=env, stdout=log, stderr=subprocess.STDOUT, check=True)
        attempts = [json.loads(line[6:])["n"] for line in (directory / "log").read_text().splitlines()
                    if line.startswith("ADMIT ")]
        after = int(args.ledger.read_text())
        if attempts != list(range(used + 1, after + 1)) or after - used > trial["limit"]:
            raise RuntimeError("Unexpected outbound count or concurrent use")
        report = json.loads((directory / "trial.json").read_text())
        if trial["arm"] == "probe":
            print([(s["game"], s.get("hit"), s.get("first"), s.get("ms")) for s in report["screens"]], flush=True)
        else:
            print(time.strftime("%T"), name, report["stage"], report.get("score"),
                  "wire", int(args.ledger.read_text()) - used, flush=True)
            # A connection can fail before any generation or start click.
            # Keep that attempt separate and debit the shared allowance.
            failed = directory.with_name(name + "-not-started")
            if (args.retry_empty and not failed.exists() and empty_start(report, (directory / "log").read_text())
                    and after + trial["limit"] + sum(t["limit"] for _, t in remaining) <= args.approved):
                directory.rename(failed)
                remaining.appendleft((name, trial))
                continue
            if report["stage"] != "scored" and not args.calibrate:
                raise RuntimeError("Review the unscored attempt before continuing")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--model", choices=MODELS)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--probes", action="store_true")
    mode.add_argument("--calibrate", action="store_true")
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--mini", type=Path, required=True)
    parser.add_argument("--approved", type=int, default=0)
    parser.add_argument("--preconnect", action="store_true",
                        help="Both players start their counted handshake at grant, during page setup.")
    parser.add_argument("--ledger", type=Path)
    parser.add_argument("--only", nargs="+", choices=GAMES)
    parser.add_argument("--retry-empty", action="store_true",
                        help="One new connection only if there was no decision, input or start")
    parser.add_argument("--live", action="store_true")
    run(parser.parse_args())
