"""Audit the synthetic --check-fields corpus. No OS input or model calls."""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import re
from statistics import median

VOICES = ("Tingting", "Reed", "Sandy", "Eddy", "Flo", "Rocko", "Shelley")
CASES = Path("clients/desktop/tests/ReviewChecks.swift")


def commands():
    # Read only the public test table. Indexes alone would not detect drift.
    content = (Path(__file__).resolve().parents[3] / CASES).read_text()
    rows = re.findall(r'^\s*\("([^"]+)", "([^"]+)", "([^"]*)"\),\s*$', content, re.M)
    if len(rows) != 40 or [bool(x[2]) for x in rows] != [True] * 20 + [False] * 20:
        raise ValueError("Unexpected field test corpus")
    return rows


def words(text):
    return "".join(c.casefold() for c in text if c.isalnum())


def voice_result(log, cases):
    speech = [s.split(maxsplit=4) for s in log if s.startswith("speech ")]
    outcomes = [s.split() for s in log if s.startswith("case ")]
    numbers = list(range(len(cases)))
    if ([int(s[1]) for s in speech] != numbers or [int(s[1]) for s in outcomes] != numbers
            or not any(s.startswith("ready true ") for s in log)):
        raise ValueError("Incomplete or reordered speech cases")
    result = dict(eligible=[], exact=[], matched=[], wrong=[], final_ms=[], proposal_ms=[])
    for i, (utterance, decision, (_, expected, target)) in enumerate(zip(speech, outcomes, cases)):
        status, outcome = utterance[2], decision[2]
        if status not in ("ready", "hold") or outcome not in ("matched", "wrong", "defer"):
            raise ValueError("Unexpected status")
        if outcome != "defer" and (status != "ready" or (outcome == "matched" and not target)):
            raise ValueError("Invalid suggestion")
        if status == "ready":
            result["eligible"].append(i)
        if len(utterance) == 5 and words(utterance[4]) == words(expected):
            result["exact"].append(i)
        if outcome != "defer":
            result[outcome].append(i)
        result["final_ms"].append(int(utterance[3]))
        result["proposal_ms"].append(int(decision[3]))
    summary = f"matched {len(result['matched'])} wrong {len(result['wrong'])}"
    if [s for s in log if s.startswith("matched ")] != [summary]:
        raise ValueError("Unverified field results")
    return result


def report(root):
    cases = commands()
    voices = {name: voice_result((root / (name + ".log")).read_text().splitlines(), cases)
              for name in VOICES}

    def count(key, lower, upper):
        return sum(lower <= i < upper for v in voices.values() for i in v[key])

    summary = dict(positive=140, positive_exact=count("exact", 0, 20),
                   positive_eligible=count("eligible", 0, 20),
                   correct=count("matched", 0, 20), incorrect=count("wrong", 0, 20),
                   negative=140, unwanted=count("wrong", 20, 40),
                   p50_final_ms=median(t for row in voices.values() for t in row["final_ms"] if t >= 0))
    return dict(source=str(CASES), corpus_sha256=sha256(json.dumps(cases).encode()).hexdigest(),
                rate=188, summary=summary, voices=voices)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    data = report(args.root)
    if args.out:
        args.out.write_text(json.dumps(data, indent=1) + "\n")
    print(data["summary"])
