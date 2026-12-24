"""Matcher checks. No model, desktop permissions or private application windows."""
import os
import unittest

from score import validate


class Ladders(unittest.TestCase):
    def test_incomplete_levels_and_voids_cannot_improve_the_mean(self):
        rows = [dict(level=i, score=100 * i, seed="live-01", voided=False) for i in range(1, 6)]
        d = dict(id="stop", mode="ladder", seed="live-01", role="agent", lang="en",
                 complete=True, version="test", valid=5, initialLevel=1, rounds=rows, average=300)
        self.assertEqual(validate("stop", d)["score"], 300)
        for change in (dict(mode="single"), dict(valid=4), dict(rounds=rows[1:]),
                       dict(average=400), dict(complete=False), dict(lang="zh")):
            with self.assertRaises(ValueError):
                validate("stop", {**d, **change})
        for change in (dict(voided=True), dict(level=3), dict(seed="practice")):
            with self.assertRaises(ValueError):
                validate("stop", {**d, "rounds": [{**rows[0], **change}, *rows[1:]]})

    def test_cups_uses_weighted_points(self):
        rows = [dict(level=k // 2 + 1, points=20, seed=str(k)) for k in range(10)]
        data = dict(game="A1-cups", player=dict(type="agent"), mode="ladder", version="test",
                    seedBase="A1-official-v1", rounds=rows, score=200, endedAt="now",
                    summary=dict(score=200, rounds=10, flags=[]), env=dict(viewport=[1280, 800]))
        self.assertEqual(validate("cups", data)["score"], 200)
        data["summary"]["flags"].append("blur")
        with self.assertRaises(ValueError):
            validate("cups", data)


@unittest.skipUnless(os.getenv("JEEVES_TEST_ARENA_VIEWPORT") == "1", "Opt in to isolated Chromium")
class Browser(unittest.IsolatedAsyncioTestCase):
    async def test_many_sound_sources_produce_one_mixed_stream(self):
        from playwright.async_api import async_playwright
        from sound import MIX
        async with async_playwright() as pw:
            b = await pw.chromium.launch(args=["--mute-audio"])
            page = await b.new_page(offline=True)
            blocks = []
            await page.expose_function("playbackBlock", lambda msg: blocks.append(msg["rms"]))
            await page.add_init_script(script=MIX)
            await page.goto("data:text/html,<button>play</button>")
            await page.evaluate("""() => {
                const c = new AudioContext({sampleRate: 48000});
                const node = c.createScriptProcessor.bind(c);
                window.created = 0;
                c.createScriptProcessor = (...args) => { window.created++; return node(...args); };
                document.querySelector("button").onclick = () => {
                  c.resume();
                  for (let i = 0; i < 64; i++) {
                    const o = c.createOscillator(), g = c.createGain();
                    g.gain.value = 0.003;
                    o.connect(g);
                    g.connect(c.destination);
                    o.start(); o.stop(c.currentTime + 0.6);
                  }
                };
            }""")
            await page.click("button")
            await page.wait_for_timeout(900)
            self.assertEqual(await page.evaluate("window.created"), 1)
            self.assertTrue(any(x > 0.04 for x in blocks))
            # 1024 samples per block at 48 kHz, one stream for all sources.
            self.assertLess(len(blocks), 60)
            await b.close()

    async def test_empty_start_does_not_replay_a_decision_or_an_effect(self):
        from tournament import empty_start
        report = dict(stage="no_start", actions=[], views=[{}])
        self.assertTrue(empty_start(report, "PEER_FAILURE 1"))
        for msg in ("PEER {}", "DECISION {}"):
            self.assertFalse(empty_start(report, msg))
        for change in (dict(actions=[{}]), dict(started=1), dict(stage="scored"), dict(views=[{}, {}])):
            self.assertFalse(empty_start({**report, **change}, ""))

    async def test_shared_inputs_reject_global_shortcuts_and_invalid_points(self):
        from controls import key, point
        self.assertEqual(key("return"), "Enter")
        self.assertEqual(key("down"), "ArrowDown")
        self.assertEqual(point(1279, 799), (1279, 799))
        for name in ("command", "F12", "ctrl+v", "meta", "reload", "alt"):
            with self.assertRaises(ValueError):
                key(name)
        for xy in ((1280, 100), (10, 800), (0, -10), (False, 0)):
            with self.assertRaises(ValueError):
                point(*xy)
