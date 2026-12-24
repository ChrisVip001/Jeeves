"""Check the independent AppKit receiver's timestamps, cue decisions and limits."""
import argparse
from bisect import bisect_right
from collections import Counter
import json
import math
from pathlib import Path
from statistics import median

GAPS = [100, 140, 180, 220, 280]


def percentiles(sample):
    data = sorted(sample)
    return dict(count=len(data), p50=median(data), p90=data[math.ceil(.9 * len(data)) - 1],
                maximum=data[-1]) if data else dict(count=0)


def score(gap, changes, actions):
    """A hit requires the correct key while the corresponding signal is on."""
    if len(changes) != 6 or any(a >= b for a, b in zip(changes, changes[1:])) or len(actions) > 6:
        raise ValueError("Invalid sweep")
    hits = set()
    delivered = []
    for key, sampled, sent, received in actions:
        if (key not in ("b", "space") or not sampled <= sent <= received
                or sent - sampled > 200 or (delivered and received < delivered[-1]["received"])):
            raise ValueError("Invalid receipt")
        index = bisect_right(changes, received) - 1
        timely = (0 <= index < 6 and index not in hits
                  and received < changes[-1] + gap and key == ("b", "space")[index % 2])
        if timely:
            hits.add(index)
        delivered.append(dict(key=key, sample=sampled, sent=sent, received=received, hit=timely))
    return dict(gap_ms=gap, changes=changes, deliveries=delivered, hit=len(hits))


def report(lines):
    runs = []
    fixed = []
    single = []
    repeat = []
    for line in lines:
        fields = line.split()
        if line.startswith("SWEEP "):
            times = [int(t) for t in fields[2].split(",")]
            runs.append((int(fields[1]), times, []))
        elif line.startswith("SWITCH_MS "):
            mode, key = fields[1:3]
            sample, sent, received = map(int, fields[3:])
            if not 0 <= sent - sample <= 200 or sent > received:
                raise ValueError("Invalid key timing")
            if mode == "sweep":
                runs[-1][2].append((key, sample, sent, received))
            else:
                fixed.append((mode, key, sent - sample, received - sample))
        elif line.startswith("REPEAT_MS repeat "):
            sample, sent, received = map(int, fields[2:])
            repeat.append(received - sample)
        elif line.startswith("CUE_MS "):
            single.append(int(fields[2]))
    if not any("PASS isolated color changes" in s for s in lines):
        raise ValueError("Incomplete fixture")
    if len(single) != 6 or len(repeat) != 6:
        raise ValueError("Incomplete single or repeating cue series")
    if Counter(g for g, _, _ in runs) != Counter(GAPS * 4):
        raise ValueError("Expected four repeats at every gap")
    if ([t[1] for t in fixed if t[0] == "alternate"] != ["b", "space"] * 3 or
            [t[1] for t in fixed if t[0] == "mixed"] != ["space", "b", "a", "space", "a", "b"] * 5):
        raise ValueError("Missed or wrong switch")
    batches, summary = [], {}
    for gap, times, actions in runs:
        start = times[0]
        relative = [(k, a - start, b - start, c - start) for k, a, b, c in actions]
        batches.append(score(gap, [t - start for t in times], relative))
    for gap in GAPS:
        selected = [b for b in batches if b["gap_ms"] == gap]
        deliveries = [r for b in selected for r in b["deliveries"]]
        summary[gap] = dict(expected=6 * len(selected), delivered=len(deliveries),
                            correct_in_time=sum(b["hit"] for b in selected),
                            sample_to_app_ms=percentiles(r["received"] - r["sample"] for r in deliveries),
                            period_ms=percentiles(t - s for b in selected
                                                 for s, t in zip(b["changes"], b["changes"][1:])))
    return dict(one_shot_ms=single, repeat_ms=repeat,
                switching_ms={group: percentiles(row[-1] for row in fixed
                                                  if (row[1] == "a") == (group == "audio"))
                              for group in ("audio", "video")},
                switching=fixed, sweep=summary, batches=batches)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    data = report(args.log.read_text().splitlines())
    if args.out:
        args.out.write_text(json.dumps(data, indent=1) + "\n")
    print("Fixed", data["switching_ms"])
    for ms, result in data["sweep"].items():
        print(ms, result)
