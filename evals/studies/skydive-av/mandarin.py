"""Reproduce the paired offline Mandarin trial. No model API or microphone."""
import argparse
import contextlib
import hashlib
import io
import json
import math
from pathlib import Path
from statistics import median
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "desktop"))
import dictation as d

SHARD = "f5165f81ce7e5808835a10ac52fe3c57b9656e6f4e7207c77f0d86753fd3f422"
INDEPENDENT = "48b49b8494ee39f51cd598f3c065e903057c7aa10e90e6af4f7796a37c657fc5"
STOP = {"stop", "brief", "cancel", "dismiss", "takeover", "abort"}


def recordings(shard, digest=SHARD):
    import numpy as np
    import pyarrow.parquet as pq
    import soundfile as sf
    with shard.open("rb") as f:
        if hashlib.file_digest(f, "sha256").hexdigest() != digest:
            raise ValueError("Use the pinned public test shard")
    source = pq.ParquetFile(shard)
    keep = {int((i + .5) * source.metadata.num_rows // 64) for i in range(64)}
    offset = 0
    for batch in source.iter_batches(batch_size=64):
        for row in batch.to_pylist():
            if offset in keep:
                data, rate = sf.read(io.BytesIO(row["audio"]["bytes"]), dtype="float32")
                if data.ndim != 1:
                    raise ValueError("Expected mono")
                samples = np.interp(np.arange(0, len(data), rate / d.RATE), np.arange(len(data)), data)
                samples = samples.astype(np.float32)
                voiced = np.where(abs(samples) > .005)[0]
                frames = samples[max(0, voiced[0] - d.CHUNK):voiced[-1] + d.CHUNK]
                yield str(offset), row["text"], frames.tolist()
            offset += 1


def batches(shard, independent=None):
    import numpy as np
    sets = [("Tingting", d.STANDARD), ("Tingting", d.TRANSFER), ("Reed", d.TRANSFER)]
    sets.extend((v, d.CHALLENGE) for v in ["Tingting", "Reed", "Sandy", "Eddy"])
    sets.extend((v, d.FOLLOWUP) for v in ["Tingting", "Flo", "Rocko", "Shelley"])
    with tempfile.TemporaryDirectory() as temp:
        for name, tests in sets:
            voice = name if name == "Tingting" else name + " (中文（中国大陆）)"
            yield name, [(key, text, np.asarray(d.synthesize(text, speed, rms, temp, voice),
                                                dtype="float32").tolist()) for key, text, rms, speed in tests]
    if shard:
        yield "AISHELL", list(recordings(shard))
    if independent:
        yield "AISHELL-2nd-shard", list(recordings(independent, INDEPENDENT))


def sample_id(rows):
    return [(r["voice"], r["case"], r["characters"], r["pcm_sha256"]) for r in rows]


def summary(rows):
    if any(r["first_caption_ms"] is not None and r["first_caption_ms"] < 0 for r in rows):
        raise ValueError("Caption before audio. Inspect utterance pairing.")
    def latency(key):
        v = sorted(r[key] for r in speech if r[key] is not None)
        return dict(n=len(v), p50=median(v), p90=v[math.ceil(.9 * len(v)) - 1]) if v else None
    speech = [r for r in rows if r["characters"]]
    stopped = [r for r in speech if r["case"] in STOP]
    ready = [r for r in speech if not r["unclear"] and not r["local_stop"] and r["utterances"] == 1]
    return dict(speech=len(speech), exact=sum(r["exact"] for r in speech),
                characters=sum(r["characters"] for r in speech), edits=sum(r["errors"] for r in speech),
                cer_percent=round(100 * sum(r["errors"] for r in speech) / sum(r["characters"] for r in speech), 2),
                stop_cases=len(stopped), stopped=sum(bool(r["local_stop"]) for r in stopped),
                held=sum(bool(r["unclear"] or r["local_stop"]) for r in speech),
                eligible=len(ready), eligible_exact=sum(r["exact"] for r in ready),
                eligible_different=sum(not r["exact"] for r in ready),
                wrong_segments=sum(r["utterances"] != int(bool(r["characters"])) for r in rows),
                extra_onsets=sum(len(r["onsets_ms"]) > 1 for r in speech),
                non_speech=sum(not r["characters"] for r in rows),
                noise_triggered=sum(bool(r["onsets_ms"]) for r in rows if not r["characters"]),
                caption_ms=latency("first_caption_ms"), final_ms=latency("final_after_end_ms"))


def paired(before, after):
    if not before or sample_id(before) != sample_id(after):
        raise ValueError("Unpaired speech inputs")
    result = {}
    for dataset, count in [("synthetic", 136), ("AISHELL", 64), ("AISHELL-2nd-shard", 64)]:
        def subset(rows):
            return [r for r in rows if (r["voice"] if r["voice"].startswith("AISHELL") else "synthetic") == dataset]
        a, b = subset(before), subset(after)
        if not a and dataset != "synthetic":
            continue
        if len(a) != count or len({(r["voice"], r["case"]) for r in a}) != count:
            raise ValueError("Incomplete or repeated cases")
        pcm = hashlib.sha256("".join(r["pcm_sha256"] for r in a).encode("ascii")).hexdigest()
        result[dataset] = dict(pcm_manifest=pcm, before=summary(a), after=summary(b),
                               gained=sum(not x["exact"] and y["exact"] for x, y in zip(a, b)),
                               lost=sum(x["exact"] and not y["exact"] for x, y in zip(a, b)))
    return result


def replay_pairs(output, before, after, groups):
    """Generate each batch once. Alternate which decoder gets the first run."""
    arms = [("before", before), ("after", after)]
    logs = [[], []]
    for j, (name, items) in enumerate(groups):
        for i in (j % 2, 1 - j % 2):
            arm, helper = arms[i]
            path = output / f"{j}-{arm}.jsonl"
            print(j, name, arm, len(items), file=sys.stderr, flush=True)
            with path.with_suffix(".tmp").open("x") as out, contextlib.redirect_stdout(out):
                d.replay(helper, items, arm, name)
            rows = [json.loads(line) for line in path.with_suffix(".tmp").read_text().splitlines()]
            if [(r["voice"], r["arm"], r["case"]) for r in rows] != [
                    (name, arm, case) for case, _, _ in items]:
                raise ValueError("Incomplete or unpaired replay")
            path.with_suffix(".tmp").rename(path)
            logs[i].extend(rows)
    return paired(*logs)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("output", type=Path)
    p.add_argument("--baseline", type=Path, required=True)
    p.add_argument("--current", type=Path, default=d.DEFAULT)
    p.add_argument("--shard", type=Path)
    p.add_argument("--independent", type=Path)
    args = p.parse_args()
    args.output.mkdir(parents=True, mode=0o700, exist_ok=False)
    data = list(batches(args.shard, args.independent))
    print(json.dumps(replay_pairs(args.output, args.baseline, args.current, data), indent=2))


if __name__ == "__main__":
    main()
