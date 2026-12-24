"""Post-run diagnostic only. This module has no input or player interface."""
import argparse
from collections import Counter
import json
from pathlib import Path
from random import Random
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "desktop"))


def on_beat(notes, want, shiftable):
    """Try one low intervening note between adjacent beats of a long motif."""
    n = len(want)
    if n < 5 or n > 12:
        return False
    for size in range(n, min(len(notes), 2 * n - 1) + 1):
        seq = notes[-size:]
        start, root = seq[0]
        step = (seq[-1][0] - start) / (n - 1)
        if not 200 <= step <= 500:
            continue
        shift = root - want[0] if shiftable else 0
        i = 0
        for j, target in enumerate(want):
            due = start + step * j
            if (i < size and j and abs(seq[i][0] - (due - step / 2)) <= 35
                    and seq[i][1] <= shift + min(want[j - 1], target)):
                i += 1
            if i == size or abs(seq[i][0] - due) > 35 or seq[i][1] != target + shift:
                break
            i += 1
        else:
            if i == size:
                return True
    return False


def tail_diagnosis(trial):
    """Use only the model's proposed cues and the retained tail, never a score."""
    notes = trial["notes_ms_midi"]
    for event in trial["notes"]:
        if event.get("cue") not in ("tune", "transpose"):
            continue
        times = []
        for i, (at, _) in enumerate(notes):
            if (event["armed"] <= at < event["armed"] + 8000
                    and on_beat(notes[:i + 1], event["values"], event["cue"] == "transpose")):
                times.append(at)
        if times:
            yield dict(armed=event["armed"], heard_ms=times, dispatched=event.get("dispatch"))


def stimulus(case, pitches, step, rng):
    import numpy as np
    notes = list(pitches)
    if case == "wrong_interval":
        notes[3] += 1
    if case == "unrelated":
        notes = [rng.randint(60, 85) for _ in notes]
    out = np.zeros(len(notes) * step * 16, dtype=np.float32)
    t = np.arange(16 * 100) / 16000

    def pulse(at, pitch):
        out[at * 16:at * 16 + len(t)] += .1 * np.sin(2 * np.pi * 440 * 2 ** ((pitch - 69) / 12) * t)
    for i, pitch in enumerate(notes):
        if case != "missing" or i != 2:
            pulse(step * i, pitch)
        if i % 2 == 0 and i + 1 < len(notes) and case in {
                "low_extra", "high_extra", "wrong_interval", "missing", "literal_low"}:
            pulse(step * i + step // 2, 88 if case == "high_extra" else 49 + i)
    if case == "passing":
        # A different, longer piece with one additional required note.
        i = rng.randrange(len(notes) - 1)
        pulse(step * i + rng.randint(105, step - 105), rng.randint(47, 84))
    return out


def diagnostic(n=32):
    from tones import Tones

    rng = Random(24)
    negative = Random(40)
    counts = {}
    for sample in range(n):
        want = [rng.randint(65, 77) for _ in range(7)]
        shift = [-5, 0, 3, 6][sample % 4]
        shiftable = shift != 0
        heard = [x + shift for x in want]
        step = [240, 280, 320, 400][(sample // 4) % 4]
        for case in ["solo", "low_extra", "wrong_interval", "missing", "high_extra",
                     "literal_low", "passing", "unrelated"]:
            row = counts.setdefault(case, Counter())
            row["trials"] += 1
            track = Tones()
            # literal_low is exactly the same waveform as low_extra. If the
            # extra notes are intentional, ignoring them is a false trigger.
            wave = stimulus(case, heard, step, negative)
            previous = 0
            strict = relaxed = False
            for i in range(0, len(wave), 320):
                track.feed(wave[i:i + 320], (i + 320) / 16)
                notes = list(track.notes)
                if len(notes) > previous:
                    strict |= track.matches(want, shiftable)
                    relaxed |= on_beat(notes, want, shiftable)
                    previous = len(notes)
            row["shipped"] += strict
            row["on_beat"] += relaxed
            expected = [(step * i, pitch) for i, pitch in enumerate(heard)]
            row["all_main_pitches_detected"] += all(
                any(p == x and abs(ms - t) <= 35 for ms, p in notes) for t, x in expected)
    return counts


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--trial", type=Path)
    args = parser.parse_args()
    data = dict(synthetic=diagnostic())
    if args.trial:
        data["retained_tail"] = list(tail_diagnosis(json.loads(args.trial.read_text())))
    print(json.dumps(data, indent=2))
