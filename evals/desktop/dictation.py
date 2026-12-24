"""Silent, paced, on-device test of the production speech path. No mic or network."""
import argparse
import array
import base64
import hashlib
import json
import math
import random
import select
import statistics
import subprocess
import tempfile
import time
import wave
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
DEFAULT = ROOT / "target/desktop-fixture/JeevesControl.app/Contents/MacOS/JeevesControl"
RATE = 24000
CHUNK = RATE // 100
# Compare final words, not dictated punctuation. No hints or corrections go to ASR.
STANDARD = [
    ("short", "往下翻一页", .052, 180),
    ("soft", "把这个移到左边", .0028, 185),
    ("stop", "停一下", .004, 175),
    ("refer", "帮我点一下我鼠标指的这个地方", .035, 205),
    ("repair", "不是周五，我刚刚说错了，换成周六", .009, 195),
    ("digits", "把开会时间改到下午三点半", .024, 196),
    ("quiet", "先别发，我想再看一眼", .0035, 195),
    ("chain", "你先往下滑一点，然后告诉我第一行写的是什么", .018, 216),
    ("pause", "帮我把这个|改成蓝色", .02, 178),
    ("brief", "等一下", .05, 175),
    ("tap", "", 0, 180),
    ("room", "", 0, 180),
]
TRANSFER = [
    ("navigate", "切换到浏览器的第二个标签页", .017, 193),
    ("left", "点左上角那个放大镜", .021, 211),
    ("check", "不要点确认只要读给我听", .013, 183),
    ("mixed", "打开 Safari 搜索一下苹果", .027, 172),
    ("amend", "哦不对是右边第二个", .007, 183),
    ("date", "周三上午十点也可以", .005, 211),
    ("draft", "先帮我填好但别提交", .006, 205),
    ("cancel", "先别动", .004, 200),
    ("scroll", "继续往下滚动", .021, 229),
    ("split", "请把光标放在|标题后面", .015, 173),
]
FOLLOWUP = [
    ("takeover", "我来操作", .012, 187),
    ("abort", "取消操作", .007, 211),
    ("notyet", "先不要删除我再想想", .009, 164),
    ("mark", "标出最便宜的那一项", .025, 194),
    ("readback", "结果出来以后把日期念给我听", .016, 175),
    ("move", "把右边那张照片拖到中间", .022, 200),
    ("skip", "不要第一行选它下面那行", .031, 192),
    ("datechange", "下周三|哦不对改到周四", .005, 182),
    ("cross", "看一下现在在哪个窗口", .011, 200),
    ("refuse", "别点发送先检查一遍", .007, 182),
    ("start", "打开日历看看周末有没有事", .006, 206),
    ("limit", "金额最多两千五百元", .013, 186),
    ("show", "你帮我看一下上面写的是什么", .016, 212),
    ("twostep", "把这段复制下来然后打开备忘录", .01, 195),
]
CHALLENGE = [
    ("confirm", "只看一下不要发送", .016, 202),
    ("hours", "把提醒挪到明天下午", .007, 171),
    ("read", "帮我读读第三段写了什么", .02, 183),
    ("privacy", "显示最后一行别复制", .004, 211),
    ("correction", "等等我说的是左边那个", .006, 183),
    ("selection", "选中这几行然后把字放大", .014, 205),
    ("map", "在地图里面找到人民广场", .03, 190),
    ("dismiss", "我来接管", .014, 170),
    ("pausemid", "帮我在这里|插入一行空白", .018, 185),
    ("negative", "留在这一页先别往下翻", .021, 208),
    ("review", "看看金额再告诉我", .006, 194),
    ("repeat", "请你重复一遍刚才的话", .013, 169),
]
CASES = STANDARD + TRANSFER + FOLLOWUP + CHALLENGE


def synthesize(text, speed, rms, path, voice):
    for attempt in range(3):
        try:
            return render(text, speed, rms, path, voice)
        except subprocess.TimeoutExpired:
            if attempt == 2:
                raise


def render(text, speed, rms, path, voice):
    if not text:
        return [0.] * RATE
    parts = []
    for piece in text.split("|"):
        # The system voice service can hang when reopening a destination.
        # Render each piece to a fresh file, and bound this local setup.
        with tempfile.TemporaryDirectory(dir=path) as out:
            dst = Path(out) / "synthetic.wav"
            subprocess.run(["/usr/bin/say", "-v", voice, "-r", str(speed), "-o", dst,
                            "--data-format=LEI16@24000", piece], timeout=15, check=True)
            with wave.open(str(dst), "rb") as audio:
                assert audio.getnchannels() == 1 and audio.getframerate() == RATE
                data = array.array("h", audio.readframes(audio.getnframes()))
        active = [n for n, x in enumerate(data) if abs(x) > 80]
        if parts:
            parts.extend([0] * (RATE * 43 // 100))
        parts.extend(data[max(0, active[0] - CHUNK):active[-1] + CHUNK])
    factor = rms / math.sqrt(statistics.mean(x*x for x in parts))
    return [max(-1., min(1., x * factor)) for x in parts]


def normalize(text):
    return "".join(x for x in text.casefold() if x.isalnum())


def edits(s, t):
    row = list(range(len(t) + 1))
    for i, a in enumerate(s):
        old, row = row, [i + 1]
        for j, b in enumerate(t):
            row.append(min(old[j + 1] + 1, row[j] + 1, old[j] + (a != b)))
    return row[-1]


def candidates(event):
    # Test-only oracle. Count availability of a reading, never substitute it
    # in the product, or mistake a match here for a correct transcription.
    raw = event["text"].encode("utf-16-le")
    variants = [b""]
    start = 0
    for choice in event.get("alternatives", [])[:12]:
        pos = choice["start_utf16"] * 2
        heard = choice["heard"].encode("utf-16-le")
        if pos < start or raw[pos:pos + len(heard)] != heard:
            continue
        alt = choice["alternative"].encode("utf-16-le")
        variants = [v + raw[start:pos] + option for v in variants for option in (heard, alt)]
        start = pos + len(heard)
    return {normalize((v + raw[start:]).decode("utf-16-le")) for v in variants}


def update_pending(pending, event):
    # Both native decoders stamp onset, partial and final with the same
    # gate version. Never attach a late final to the next recording.
    token = event["id"]
    if "onset_ms" in event:
        if token in pending:
            raise ValueError("Repeated speech onset")
        pending.add(token)
    elif token not in pending:
        raise ValueError("Caption without a matching onset in this recording")
    elif event["final"]:
        pending.remove(token)


def trial(child, name, text, samples):
    rng = random.Random(9087)
    prefix = RATE // 2
    pcm = [0.] * prefix + samples + [0.] * RATE
    noise = .003 if name == "room" else .00032
    pcm = [x + rng.uniform(-noise, noise) for x in pcm]
    if name == "tap":
        pcm[prefix:prefix + 8] = [.35] * 8
    elapsed = []
    captions = []
    onsets = []
    pending = set()
    start = time.monotonic()

    def drain(timeout=0):
        while select.select([child.stdout], [], [], timeout)[0]:
            raw = child.stdout.readline()
            if not raw:
                raise RuntimeError("Offline recognizer closed")
            event = json.loads(raw)
            update_pending(pending, event)
            if "onset_ms" in event:
                onsets.append(event["onset_ms"] - prefix // (RATE // 1000))
                timeout = 0
                continue
            elapsed.append(round((time.monotonic() - start - prefix / RATE) * 1000))
            captions.append(event)
            timeout = 0

    for offset in range(0, len(pcm), CHUNK):
        block = array.array("f", pcm[offset:offset + CHUNK])
        record = {"rate": RATE, "data": base64.b64encode(block).decode(),
                  "end_ms": (offset + len(block)) * 1000 / RATE}
        wait = start + (offset + len(block)) / RATE - time.monotonic()
        if wait > 0:
            time.sleep(wait)
        child.stdin.write(json.dumps(record).encode() + b"\n")
        drain()
    deadline = time.monotonic() + 6
    while time.monotonic() < deadline and (pending or (text and not onsets)):
        drain(.025)
    if pending or (elapsed and elapsed[0] < 0):
        raise RuntimeError(f"Unsettled recognition for {name}, refusing to mix trials")
    result = "".join(c["text"] for c in captions if c["final"])
    expected = normalize(text)
    final = [i for i, c in enumerate(captions) if c["final"]]
    complete = [i for i, c in enumerate(captions) if expected and normalize(c["text"]) == expected]
    end = round(len(samples) * 1000 / RATE)
    return dict(case=name, actual=result,
                pcm_sha256=hashlib.sha256(array.array("f", pcm)).hexdigest(),
                exact=normalize(result) == expected and len(final) == int(bool(expected)),
                errors=edits(expected, normalize(result)), characters=len(expected),
                candidate_match=len(final) == 1 and expected in candidates(captions[final[0]]),
                unclear=len(final) == 1 and bool(captions[final[0]].get("unclear")),
                local_stop=len(final) == 1 and captions[final[0]].get("stop"),
                onsets_ms=onsets,
                first_caption_ms=elapsed[0] if elapsed else None,
                complete_caption_after_end_ms=elapsed[complete[0]] - end if complete else None,
                final_after_end_ms=elapsed[final[-1]] - end if final else None,
                utterances=len(final), events=len(captions))


def replay(helper, data, arm, voice):
    with subprocess.Popen([helper, "--listen-pcm"], stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, bufsize=0) as child:
        try:
            if not select.select([child.stdout], [], [], 20)[0] or not json.loads(
                    child.stdout.readline())["ready"]:
                raise RuntimeError("On-device speech not ready")
            for case in data:
                record = trial(child, *case)
                record.update(arm=arm, voice=voice)
                print(json.dumps(record, ensure_ascii=False), flush=True)
        finally:
            child.stdin.close()
            child.wait(timeout=5)
        if child.returncode:
            raise RuntimeError("Recognition failed")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--helper", type=Path, default=DEFAULT)
    parser.add_argument("--baseline", type=Path, help="Also replay the same samples on this older helper first")
    parser.add_argument("--voice", default="Tingting")
    group = parser.add_mutually_exclusive_group()
    for name, cases in (("transfer", TRANSFER), ("challenge", CHALLENGE), ("followup", FOLLOWUP)):
        group.add_argument("--" + name, action="store_const", dest="suite", const=cases)
    group.add_argument("--cases", nargs="+", choices=[case[0] for case in CASES])
    args = parser.parse_args()
    selected = ([c for c in CASES if c[0] in args.cases] if args.cases
                else args.suite or STANDARD)
    with tempfile.TemporaryDirectory() as temp:
        data = [(name, text, synthesize(text, speed, rms, temp, args.voice))
                for name, text, rms, speed in selected]
    if args.baseline:
        replay(args.baseline, data, "baseline", args.voice)
    replay(args.helper, data, "current", args.voice)


if __name__ == "__main__":
    main()
