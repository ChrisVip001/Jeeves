"""Offline browser delivery timed by the test page. No paid model or Arena task."""
import argparse
import asyncio
import json
import math
from pathlib import Path
from statistics import median
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "desktop"))
from match import async_playwright, new_page
from player import Jeeves
from viewport import Tab, configuration

# This is a synthetic instrument, not injected into any scored trial.
# It records the last note's speaker timestamp, the visual transition and
# the key received by the page. Its clock stays private until after each input.
FIXTURE = """<!doctype html><body style="margin:0;background:white">
<button onclick="window.context=new AudioContext({sampleRate:48000});context.resume()">Enable</button>
<script>
window.hits = [];
addEventListener("keydown", e => {
  const stamp = context.getOutputTimestamp();
  hits.push({key:e.key, when:performance.now(),
    heard:stamp.performanceTime+(window.last-stamp.contextTime)*1000, shown:window.shown});
});
window.sound = (pitches) => {
  const t = context.currentTime + .14;
  pitches.forEach((note,i) => {
    const o = context.createOscillator(), g = context.createGain();
    g.gain.value = 0.16;
    o.frequency.value = 440 * 2**((note - 69)/12);
    o.connect(g); g.connect(context.destination);
    window.last = t + i*.235;
    o.start(last); o.stop(last + .15);
  });
};
window.paint = () => {
  setTimeout(() => requestAnimationFrame(() => {
    document.body.style.background = "rgb(20,222,20)";
    window.shown = performance.now();
  }), 170);
};
</script>"""


async def trial(page, tab, count):
    await tab.playback.attach(page)
    await page.goto("data:text/html," + FIXTURE)
    await tab.playback.synchronize(page)
    import time
    tab.clock = time.monotonic()
    await page.click("button")
    player = Jeeves(tab, "")
    workers = [asyncio.create_task(tab.sample()), asyncio.create_task(tab.playback.listen())]
    results = []
    try:
        await tab.fresh(-1)
        for i in range(count * 2):
            hue = i % 2
            if hue:
                args = ["d", "color", 600, 300, 120]
                await page.evaluate("paint()")
            else:
                base = 53 + i % 14
                motif = [base, base + 5, base + 3]
                shift = i % 4 == 2
                phrase = [base, base + 4, base + 3]  # one wrong interval
                phrase += [p + 2 * shift for p in motif]
                args = ["a", "transpose" if shift else "tune", *motif]
                await page.evaluate("(pitches) => sound(pitches)", phrase)
            view = "v" + str(i + 1)
            player.view, player.seen = view, tab.current
            report = await player.act(dict(view=view, op="on", args=args))
            if report["status"] != "applied" or not report["fresh"]:
                raise ValueError((i, report, list(tab.playback.tones.notes)))
            hits = await page.evaluate("hits")
            hit = hits[-1]
            delay = hit["when"] - hit["shown" if hue else "heard"]
            if len(hits) != i + 1 or hit["key"] != args[0] or not 0 <= delay <= 250:
                raise ValueError((i, hit, delay, len(hits)))
            results.append(dict(kind=args[1], hit_ms=round(delay, 1), **tab.notes[-1]))
            if hue:
                await page.evaluate("document.body.style.background='white'")
            await tab.fresh(tab.now())
        return dict(trials=results, max_frame_gap=tab.max_gap, audio_lag=tab.playback.late,
                    reordered=tab.playback.reordered, blocks=tab.playback.blocks)
    finally:
        tab.end.set()
        for worker in workers:
            worker.cancel()
        await asyncio.gather(*workers, return_exceptions=True)


def summarize(data):
    out = {}
    for field in ("sound", "color"):
        times = sorted(r["hit_ms"] for r in data["trials"] if (r["kind"] == "color") == (field == "color"))
        out[field] = dict(count=len(times), median=median(times),
                          p90=times[math.ceil(.9 * len(times)) - 1], worst=max(times))
    return out


async def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mini", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--pairs", type=int, default=12)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as runs:
        cfg = configuration(dict(mini=str(args.mini.resolve()), model="gpt-6.1-terra", limit=10), runs)
        async with async_playwright() as pw:
            browser = await pw.chromium.launch(args=["--mute-audio"])
            page = await new_page(browser)
            result = await trial(page, Tab(page, cfg), args.pairs)
            await browser.close()
    args.output.write_text(json.dumps(result, indent=2))
    print(json.dumps(summarize(result)))


if __name__ == "__main__":
    asyncio.run(main())
