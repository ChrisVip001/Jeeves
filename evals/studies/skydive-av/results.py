"""Audit the paired public trials, then add sensor and response timings."""
import argparse
from collections import Counter
import json
from pathlib import Path
from statistics import median
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "skydive-paired"))
import paired_report as arena


def timings(values):
    valid = [v for v in values if v is not None]
    if any(v < 0 for v in valid):
        raise ValueError("Negative time")
    return (dict(n=len(valid), p50=median(valid), p90=arena.upper_rank(valid, .9), maximum=max(valid))
            if valid else dict(n=0))


def before_first_input(views, first_ms):
    # The native bridge increments the same request ID for observe and act.
    # Consecutive observations prove that no act reached the adapter. They
    # cannot identify the rejected argument without logging the model call.
    ids = [v["id"] for v in views if v["t"] <= first_ms]
    if not ids or any(a >= b for a, b in zip(ids, ids[1:])):
        raise ValueError("Invalid initial observations")
    return dict(observations=len(ids), no_act=sum(b == a + 1 for a, b in zip(ids, ids[1:])))


def inspect(root, row):
    arm = row["arm"]
    folder = root / (row["game"] + "-" + arm)
    trial, spec = (arena.load(folder / p) for p in ("trial.json", "spec.json"))
    arena.require(spec.get("preconnect") is True and trial.get("grant_to_ready_ms", -1) >= 0,
                  folder, "Both players must preconnect at grant")
    arena.require(row["model"] == "gpt-6.1-terra" and row["interval_ms"] == 85
                  and row["vad"] == "silero" and row["asr"] == "local:sensevoice-int8"
                  and row["resolution"] == [1280, 800] and row["language"] == "en",
                  folder, "Changed conditions")
    replies = arena.records(folder, "PEER" if arm == "mini" else "DECISION")
    payloads = [x["bytes"] for x in arena.records(folder, "ADMIT") if x["bytes"]]
    first = [r["wire_first" if arm == "mini" else "first"] for r in replies]
    arena.require(all(t is None or 0 <= t <= r["ms"] + 1 for t, r in zip(first, replies)),
                  folder, "Invalid first delta")
    cues = [item for item in trial["notes"] if "armed" in item]
    sent = [c for c in cues if "dispatch" in c]
    arena.require(len({c["dispatch"] for c in sent}) == len(sent), folder,
                  "An input cannot satisfy two one-shot cues")
    for c in sent:
        arena.require(c["armed"] < c["matched"] <= c["dispatch"] and any(
            a["verb"] == "press" and a["t"] == c["dispatch"] and a["args"]["keys"] == [c["key"]]
            and "end" in a and "error" not in a for a in trial["actions"]),
            folder, "Missing cue or acknowledged key")
    voice = trial["captions"]
    arena.require(all(0 <= c["at"] <= c["decoded"] for c in voice),
                  folder, "Caption precedes playback")
    after = (trial["stopped"] or {}).get("t", trial["elapsed"])
    startup = (before_first_input(trial["views"], row["start_input_ms"])
               if arm == "jeeves" else None)
    return dict(setup_ms=trial["grant_to_ready_ms"], startup=startup,
                grant_to_input_ms=trial["grant_to_ready_ms"] + row["start_input_ms"],
                payload_bytes=payloads,
                after_delta_ms=[max(0, r["ms"] - t) if t is not None else None
                                for r, t in zip(replies, first)],
                first_delta_ms=first, caption_after_onset_ms=[c["decoded"] - c["at"] for c in voice],
                final_captions=sum(bool(c["final"]) for c in voice),
                captions_after_stop=sum(c["at"] > after for c in voice),
                audio_max_lag_ms=trial["max_audio_lag_ms"], reordered=trial["reordered"],
                armed=dict(Counter(c["cue"] for c in cues)),
                fired=dict(Counter(c["cue"] for c in sent)),
                cue_to_input_ms=[c["dispatch"] - c["matched"] for c in sent])


def summarize(runs):
    def all_values(key):
        return [v for r in runs for v in r[key]]
    return dict(setup_ms=timings([r["setup_ms"] for r in runs]),
                payload_bytes=timings(all_values("payload_bytes")),
                first_payload_bytes=timings([r["payload_bytes"][0] for r in runs]),
                ready_to_input_ms=timings([r["start_input_ms"] for r in runs]),
                grant_to_input_ms=timings([r["grant_to_input_ms"] for r in runs]),
                first_turn_first_delta_ms=timings([r["first_delta_ms"][0] for r in runs]),
                first_delta_ms=timings(all_values("first_delta_ms")),
                after_delta_ms=timings(all_values("after_delta_ms")),
                caption_after_onset_ms=timings(all_values("caption_after_onset_ms")),
                cue_to_input_ms=timings(all_values("cue_to_input_ms")),
                audio_max_lag_ms=max(r["audio_max_lag_ms"] for r in runs),
                reordered=sum(r["reordered"] for r in runs),
                armed=dict(sum((Counter(r["armed"]) for r in runs), Counter())),
                fired=dict(sum((Counter(r["fired"]) for r in runs), Counter())))


def event_details(game, rounds):
    """Describe timing and selection separately from official hits and points."""
    events = [ev for level in rounds for ev in level["events"]]
    if game == "that":
        choices = [ev["data"] for ev in events if ev["type"] == "choice"]
        picked = [c for c in choices if c["photo"] is not None]
        return dict(no_choice=len(choices) - len(picked),
                    incorrect_choice=sum(not c["good"] for c in picked),
                    selection_ms=timings([c["ms"] for c in picked]))
    if game == "chorus":
        fires = [e["data"] for e in events if e["type"] == "fire"]
        return dict(official_delta_ms=[f.get("delta") for f in fires],
                    old_pattern=sum(bool(f.get("old")) for f in fires))

    # An on-time key can still indicate the wrong item. Compare on the
    # game's playback clock, not the frame or model response clock.
    offsets = []
    late_or_early = wrong = inside = 0
    for level in rounds:
        setup, = [e["data"] for e in level["events"] if e["type"] == "setup"]
        t = setup["timing"]
        for event in level["events"]:
            if event["type"] != "press":
                continue
            p = event["data"]
            delta = [(kind, round(1000 * (p["t"] - at))) for kind, at in setup["events"]]
            window = [kind for kind, ms in delta if -1000 * t["early"] <= ms <= 1000 * t["late"]]
            offsets.append(min((ms for kind, ms in delta if p["type"] == kind),
                               key=abs, default=None))
            if not window:
                late_or_early += 1
            elif p["type"] not in window:
                wrong += 1
            else:
                inside += 1
    return dict(nearest_same_kind_ms=offsets, outside_all_windows=late_or_early,
                inside_wrong_kind=wrong, inside_right_kind=inside)


def audio_tasks(root, runs):
    """Read public exports only after both controllers have finished."""
    out = {}
    for game in ("that", "chorus", "foley"):
        if not any(r["game"] == game for r in runs):
            continue
        data = {}
        words = []
        for arm in arena.ARMS:
            folder = root / (game + "-" + arm)
            trial = arena.load(folder / "trial.json")
            rounds = arena.load(folder / "official.json")["rounds"]
            ended = (trial["stopped"] or {}).get("t", trial["elapsed"])
            captions = [c for c in trial["captions"] if c["final"]]
            words.append(["".join(ch for ch in c["text"].casefold() if ch.isalnum())
                          for c in captions])
            counts = [r["metrics"]["Correct" if game == "that" else "Hits"] for r in rounds]
            hits, total = zip(*(map(int, v.split("/")) for v in counts))
            data[arm] = dict(by_level=counts, hits=sum(hits), total=sum(total),
                             false_alarms=sum(int(r["metrics"].get("False alarms", 0)) for r in rounds),
                             extra_presses=sum(int(r["metrics"].get("Extra presses", 0)) for r in rounds),
                             captions=len(captions), captions_after_stop=sum(c["at"] > ended for c in captions),
                             caption_ms=timings([c["decoded"] - c["at"] for c in captions]),
                             control_end_ms=ended, **event_details(game, rounds))
        if game == "that":
            data["matching_utterances_in_order"] = sum(a == b for a, b in zip(*words))
        out[game] = data
    return out


def report(root, ledger, followup=None):
    data = arena.verify(root, partial=bool(followup))
    if followup:
        primary = arena.verify(followup)
        arena.require(primary["build"] == data["build"], root, "Different builds")
        names = {r["game"] + "-" + r["arm"] for r in data["runs"]}
        actual = {p.parent.name for p in root.glob("*/spec.json")
                  if not p.parent.name.endswith("-not-started")}
        arena.require(names == actual, root, "Unpaired follow-up")
        data["followup"] = arena.check_followup(primary, data)
    data["budget"] = arena.ledger_check(ledger, 1500, data["runs"], root)
    # Preserve all official exports. Report transport effects separately
    # and exclude the entire pair if either connection ended early.
    interrupted = {r["game"] for r in data["runs"] if r["terminal"] == "transport"}
    data["transport_games"] = [g for g in arena.GAMES if g in interrupted]
    data["without_transport_failures"] = arena.comparison(
        [p for p in data["pairs"] if p["game"] not in interrupted])
    for r in data["runs"]:
        r.update(inspect(root, r))
    data["audio_tasks"] = audio_tasks(root, data["runs"])
    data["timings"] = {arm: summarize([r for r in data["runs"] if r["arm"] == arm])
                       for arm in arena.ARMS}
    return data


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("--ledger", type=Path, required=True)
    parser.add_argument("--out", type=Path)
    parser.add_argument("--followup-of", type=Path)
    args = parser.parse_args()
    data = report(args.root, args.ledger, args.followup_of)
    if args.out:
        args.out.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n")
    for k in ["budget", "overall", "groups", "timings", "by_arm"]:
        print(k, data[k])
