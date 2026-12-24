"""Audit a complete two-player public Arena tournament, without model access.
Only the official exported totals count. No zero imputation or best-of retries.
"""
import argparse
from collections import Counter
import hashlib
import json
import math
import sys
from pathlib import Path
from statistics import median, mean

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "desktop"))
from score import validate

GROUPS = {
    "A": ("cups", "penguin"), "B": ("that", "chorus", "foley"),
    "C": ("stop", "studio"), "D": ("courier", "festival"),
    "E": ("duet", "desk", "mask", "robot")
}
GAMES = [g for group in GROUPS.values() for g in group]
ARMS = ("mini", "jeeves")
COMMON = ("prompt_sha", "model", "interval_ms", "resolution", "chromium", "language",
          "asr", "vad", "seeds", "version")


def load(file):
    return json.loads(file.read_text())


def require(value, path, why):
    if not value:
        raise ValueError(f"{path}: {why}")


def records(path, tag):
    prefix = tag + " "
    return [json.loads(line[len(prefix):]) for line in (path / "log").read_text().splitlines()
            if line.startswith(prefix)]


def task_fingerprint(raw):
    # In Cups the export includes a per-round shuffle hash. In the other
    # ladders it names the edition and the generated task key. A common
    # seed alone does not guarantee both controllers saw the same tasks.
    keys = ("version", "edition", "lang", "role", "mode", "level", "key", "seed", "scriptHash", "params")
    inputs = [{k: row[k] for k in keys if k in row} for row in raw["rounds"]]
    return hashlib.sha256(json.dumps(inputs, sort_keys=True).encode()).hexdigest()


def checked_trial(path, game, arm, lock):
    s = load(path / "spec.json")
    t = load(path / "trial.json")
    require(s["hashes"] == lock and s["game"] == game and s["arm"] == arm and
            s["model"] == t["model"] and not s.get("calibrate"), path, "version or arm mismatch")
    require(t["stage"] == "scored" and t["started"] is not None, path, "no valid finish")
    require(t["language"] == "en" and t["resolution"] == [1280, 800], path, "wrong viewport")
    export = path / "official.json"
    raw = load(export)
    result = validate(game, raw)
    if game == "cups":
        key = "correct"
        passed = raw["summary"][key]
        require(not t["page_audio_blocks"], path, "Cups is screen only")
    else:
        key = "pass"
        passed = raw["passed"]
        require(raw["seed"] == "live-01", path, "unofficial seed")
    require(passed == sum(bool(r[key]) for r in raw["rounds"]), path, "wrong completion count")
    require(all(t[k] == v for k, v in result.items()), path, "official score mismatch")
    admissions = records(path, "ADMIT")
    outputs = records(path, "PEER" if arm == "mini" else "DECISION")
    require(outputs and len(outputs) <= sum(a["bytes"] > 0 for a in admissions)
            and len(admissions) <= s["limit"], path, "invalid call counts")
    indices = [a["n"] for a in admissions]
    require(indices == list(range(indices[0], indices[-1] + 1)), path, "overlapping trial")
    if (path / "receipt.json").exists():
        require(load(path / "receipt.json")["status"] != "pending", path, "unresolved receipt")
    # The export can arrive with a browser call still pending. Count it
    # separately. It is neither a confirmed action nor a known rejection.
    sent = [a for a in t["actions"] if "error" not in a and "end" in a]
    require(sent, path, "no browser input")
    require(all(0 <= a["t"] <= a["end"] <= t["elapsed"] for a in sent)
            and all(a["end"] <= b["t"] for a, b in zip(sent, sent[1:])), path, "input clock mismatch")
    reason = (t.get("stopped") or {}).get("reason")
    # A host interruption also arrives on the answer channel. It needs both
    # the transport diagnostic and a paid payload with no completed decision.
    unfinished = sum(a["bytes"] > 0 for a in admissions) - len(outputs)
    if reason == "answer" and any(
        "request was not sent" in item.get("answer", "") or "connection failed" in item.get("answer", "")
        or (unfinished and item.get("answer", "").startswith("model response was interrupted: "))
        for item in t["notes"]
    ):
        reason = "transport"
    elif reason == "host_limit_or_failure":
        reason = "transport"
    if reason == "transport" and len(admissions) == s["limit"] and not unfinished:
        reason = "ceiling"
    starts = [a["t"] for a in sent]
    data = {k: t[k] for k in COMMON}
    data.update(game=game, arm=arm, score=result["score"], rounds=result["rounds"],
                passed=passed, flags=result["flags"],
                task_sha256=task_fingerprint(raw),
                outcomes=[r["outcome"] if game == "cups" else r.get("metrics", {}) for r in raw["rounds"]],
                official_sha256=hashlib.sha256(export.read_bytes()).hexdigest(),
                first_wire=indices[0], last_wire=indices[-1], limit=s["limit"],
                attempts=len(indices), handshakes=sum(a["bytes"] == 0 for a in admissions),
                bytes=sum(a["bytes"] for a in admissions), decisions=len(outputs),
                unfinished=unfinished,
                fast=sum(q.get("effort") == "none" or q.get("pace") == "fast" for q in outputs),
                slow=sum(q.get("effort") == "low" or q.get("pace") == "review" for q in outputs),
                tools=sum(q.get("calls", 0) for q in outputs) if arm == "jeeves" else None,
                controls=len(sent), rejected=sum("error" in a for a in t["actions"]),
                unsettled=sum("error" not in a and "end" not in a for a in t["actions"]),
                verbs=dict(Counter(a["verb"] for a in sent)),
                start_input_ms=starts[0], start_ms=t["started"], last_input_ms=starts[-1],
                elapsed_ms=t["elapsed"], frames=t["frames"], max_gap_ms=t["max_frame_gap_ms"],
                audio_blocks=t["page_audio_blocks"], voice_blocks=t["voiced"], transcripts=len(t["captions"]),
                terminal=reason or "finish", controller_end_ms=(t["stopped"] or {}).get("t"),
                ms=[q["ms"] for q in outputs], input_times_ms=starts, first_output_tokens=outputs[0]["output"],
                via=dict(Counter(q["via"] for q in outputs)),
                reported=sum(q["input"] is not None and q["output"] is not None for q in outputs))
    for k in ("input", "cached", "output", "reasoning"):
        data[k] = sum(q[k] or 0 for q in outputs)
    require(data["fast"] + data["slow"] == data["decisions"] and data["cached"] <= data["input"],
            path, "unexpected usage")
    return data


def upper_rank(values, p):
    return sorted(values)[math.ceil(len(values) * p) - 1]


def summary(rows):
    times = [t for r in rows for t in r["ms"]]
    subsequent = [t for r in rows for t in r["ms"][1:]]
    gaps = [b - a for r in rows for a, b in zip(r["input_times_ms"], r["input_times_ms"][1:])]
    result = dict(count=len(rows), score=mean(r["score"] for r in rows),
                  stopped=dict(Counter(r["terminal"] for r in rows)),
                  start_input_ms=median(r["start_input_ms"] for r in rows),
                  ms=median(times), p90_ms=upper_rank(times, 0.9),
                  first_decision_ms=median(r["ms"][0] for r in rows),
                  later_decision_ms=median(subsequent) if subsequent else None,
                  first_output_tokens=median(r["first_output_tokens"] for r in rows)
                  if all(r["first_output_tokens"] is not None for r in rows) else None,
                  input_gap_ms=median(gaps) if gaps else None,
                  p90_gap_ms=upper_rank(gaps, 0.9) if gaps else None,
                  within_second=sum(g <= 1000 for g in gaps), gaps=len(gaps),
                  ending_at_limit=sum(r["attempts"] == r["limit"] for r in rows),
                  via=dict(sum((Counter(r["via"]) for r in rows), Counter())),
                  levels_passed=sum(r["passed"] for r in rows if r["game"] != "cups"),
                  levels=sum(len(r["rounds"]) for r in rows if r["game"] != "cups"))
    for key in ("attempts", "handshakes", "bytes", "unfinished", "decisions", "fast", "slow", "tools",
                "controls", "rejected", "unsettled", "input", "cached", "output", "reasoning", "reported"):
        result[key] = None if rows[0][key] is None else sum(r[key] for r in rows)
    result["uncached"] = result["input"] - result["cached"]
    return result


def ledger_check(ledger, ceiling, runs, root):
    # Count every attempt, including diagnostics and handshakes, across the
    # same experiment. Never infer billable usage from the attempt count.
    debits = {}
    phases = Counter()
    for path in sorted(ledger.parent.glob("*/*/log")):
        phase = path.parent.parent
        spec = load(path.parent / "spec.json")
        admissions = records(path.parent, "ADMIT")
        require(len(admissions) <= spec["limit"], path, "per-game limit exceeded")
        for a in admissions:
            n = a["n"]
            require(n not in debits, path, "duplicate debit")
            debits[n] = path.parent.resolve()
            phases[phase.name] += 1
    total = load(ledger)
    require(0 < total <= ceiling and sorted(debits) == list(range(1, total + 1)),
            ledger, "ledger gap or overrun")
    for r in runs:
        expected = (root / (r["game"] + "-" + r["arm"])).resolve()
        require(all(debits.get(n) == expected for n in range(r["first_wire"], r["last_wire"] + 1)),
                expected, "trial outside ledger")
    return dict(total=total, ceiling=ceiling, phases=dict(phases))


def comparison(pairs):
    if not pairs:
        return None
    return dict(games=[r["game"] for r in pairs],
                mini=mean(r["mini"] for r in pairs), jeeves=mean(r["jeeves"] for r in pairs),
                difference=mean(r["difference"] for r in pairs),
                wins=sum(r["difference"] > 0 for r in pairs),
                ties=sum(r["difference"] == 0 for r in pairs),
                losses=sum(r["difference"] < 0 for r in pairs))


def check_followup(primary, later):
    # The controller can change, the task and input pipeline cannot. Keep
    # the two reports separate even if the later score is higher.
    def fixtures(report):
        return {k: v for k, v in report["build"].items() if k != "rust"}
    require(fixtures(primary) == fixtures(later), "follow-up", "input or upstream changes")
    original = {(r["game"], r["arm"]): r for r in primary["runs"]}
    cut = max(r["last_wire"] for r in primary["runs"])
    for row in later["runs"]:
        key = (row["game"], row["arm"])
        before = original[key]
        require(row["first_wire"] > cut, key, "must run after the series")
        for field in (*COMMON, "limit", "task_sha256"):
            require(before[field] == row[field], key, f"changed {field}")
    return dict(primary_binary=primary["build"]["rust"], primary_last_attempt=cut,
                original_pairs=[p for p in primary["pairs"] if p["game"] in later["overall"]["games"]])


def verify(root, partial=False):
    lock = load(root / "build.json")
    matches, runs = [], []
    expected = {game + "-" + arm for game in GAMES for arm in ARMS}
    for spec in root.glob("*/spec.json"):
        path = spec.parent
        if path.name in expected:
            continue
        before = path.name.removesuffix("-not-started")
        require(before in expected, path, "unexpected trial")
        aborted = load(path / "trial.json")
        require(load(spec) == load(root / before / "spec.json")
                and aborted["stage"] == "no_start" and aborted["started"] is None
                and not aborted["actions"] and len(aborted["views"]) == 1
                and not records(path, "DECISION") and not records(path, "PEER")
                and not (path / "official.json").exists(), path, "cannot replace an attempted game")
    for game in GAMES:
        paths = [root / (game + "-" + arm) for arm in ARMS]
        if partial and not all((p / "trial.json").exists() for p in paths):
            continue
        left, right = [checked_trial(path, game, arm, lock) for arm, path in zip(ARMS, paths)]
        for k in (*COMMON, "limit", "task_sha256"):
            require(left[k] == right[k], root, f"{game}: unpaired {k}")
        if runs:
            require(left["model"] == runs[0]["model"], root, "model changed")
        matches.append(dict(game=game, mini=left["score"], jeeves=right["score"],
                            same_transport=len(left["via"]) == 1 and left["via"].keys() == right["via"].keys(),
                            both_active=left["terminal"] == right["terminal"] == "finish",
                            difference=right["score"] - left["score"]))
        runs.extend((left, right))
    require(bool(matches), root, "no pairs yet")
    ids = [n for r in runs for n in range(r["first_wire"], r["last_wire"] + 1)]
    require(len(ids) == len(set(ids)), root, "duplicate outbound reservation")
    without_one = {pair["game"]: mean(p["difference"] for p in matches if p != pair)
                   for pair in matches} if len(matches) == len(GAMES) else {}
    return dict(complete=len(matches) == len(GAMES), build=lock, pairs=matches,
                by_arm={a: summary([r for r in runs if r["arm"] == a]) for a in ARMS},
                overall=comparison(matches),
                groups={k: comparison([p for p in matches if p["game"] in g]) for k, g in GROUPS.items()},
                difference_omitting_one=without_one,
                sensitivity={k: comparison([p for p in matches if p[k]])
                             for k in ("same_transport", "both_active")},
                runs=runs)


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("root", type=Path)
    mode = p.add_mutually_exclusive_group()
    mode.add_argument("--partial", action="store_true", help="diagnostics only")
    mode.add_argument("--followup-of", type=Path, help="separate paired retest after a complete series")
    p.add_argument("--json", type=Path)
    p.add_argument("--ledger", type=Path, help="Total with phase/trial/log files in its directory")
    p.add_argument("--ceiling", type=int)
    args = p.parse_args()
    if (args.ledger is None) != (args.ceiling is None):
        p.error("Specify both --ledger and --ceiling")
    report = verify(args.root, args.partial or args.followup_of is not None)
    if args.followup_of is not None:
        expected = {s.parent.name for s in args.root.glob("*/spec.json")
                    if not s.parent.name.endswith("-not-started")}
        finished = {r["game"] + "-" + r["arm"] for r in report["runs"]}
        require(finished == expected, args.root, "incomplete follow-up pairs")
        report["followup"] = check_followup(verify(args.followup_of), report)
    if args.ledger:
        report["budget"] = ledger_check(args.ledger, args.ceiling, report["runs"], args.root)
        print(report["budget"])
    if args.followup_of:
        print("SEPARATE RETEST – original scores unchanged")
    elif not report["complete"]:
        print("PARTIAL – do not publish as suite results")
    for pair in report["pairs"]:
        print(pair["game"], pair["mini"], pair["jeeves"], pair["difference"])
    print(report["overall"])
    print(json.dumps(report["by_arm"], indent=2))
    if args.json:
        args.json.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n")
