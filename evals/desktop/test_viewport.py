"""Optional, real offline Chromium checks for the public Arena input adapter."""
from collections import deque
import os
import time
from types import SimpleNamespace
import unittest
from unittest.mock import patch


@unittest.skipUnless(os.environ.get("JEEVES_TEST_ARENA_VIEWPORT") == "1",
                     "Requires a local Playwright browser")
class Viewport(unittest.TestCase):
    def setUp(self):
        import arena
        self.driver = arena.sync_playwright().start()
        self.addCleanup(self.driver.stop)
        self.browser = self.driver.chromium.launch()
        self.addCleanup(self.browser.close)
        self.page = page = arena.new_page(self.browser)
        page.set_content("""
            <style>body{height:5000px;margin:0}input,button{position:absolute;width:180px;
            height:36px;top:100px}input{left:50px}button{left:400px}</style>
            <input><button onclick="this.textContent='clicked'">sample</button>
            <script>
            const input = document.querySelector("input"), button = document.querySelector("button");
            let events = [];
            onpointermove = e => { if(e.buttons) events.push(e.clientX) };
            </script>""")
        self.t = t = arena.Trial.__new__(arena.Trial)
        t.start = time.monotonic()
        t.page, t.actions, t.onset_only = page, [], False
        t.pointer, t.history, t.onsets = [0, 0], deque(maxlen=13), 0
        t.skipped = t.sequence = 0
        t.sound = SimpleNamespace(drain=lambda: None, onsets=[])
        t.done = page.locator("#results")
        t.view = "v1"
        t.current = t.sample()[0]

    def act(self, **args):
        import arena
        with patch.object(arena, "emit") as output:
            self.t.act(dict(id=2, data={"view": "v1", **args}))
        return output.call_args.kwargs

    def sequence(self):
        return self.act(op="sequence", steps=[
            dict(op="type", screen=0, x=90, y=115, text="draft"),
            dict(op="click", screen=0, x=440, y=115)])

    def test_independent_writes_need_a_new_post_input_frame(self):
        receipt = self.sequence()
        a, b = receipt["steps"]
        self.assertLess(a["submitted_ms"], a["frame_ms"])
        self.assertLessEqual(a["frame_ms"], b["submitted_ms"])
        self.assertLess(b["submitted_ms"], b["frame_ms"])
        self.assertEqual(self.page.input_value("input"), "draft")
        self.assertEqual(self.page.inner_text("button"), "clicked")
        self.assertEqual(self.sequence()["status"], "rejected")

    def test_repaint_blocks_the_remaining_target(self):
        self.page.evaluate("input.oninput = () => button.style.background = 'red'")
        receipt = self.sequence()
        self.assertEqual(len(receipt["steps"]), 1)
        self.assertEqual(self.page.inner_text("button"), "sample")

    def test_invalid_suffix_blocks_entire_sequence(self):
        for invalid in [dict(x=2000), dict(view="old"), dict(confirm=True),
                        dict(screen=1), dict(x=90), dict(op="key")]:
            bad = dict(op="click", screen=0, x=440, y=115)
            bad.update(invalid)
            status = self.act(op="sequence", steps=[
                dict(op="type", screen=0, x=90, y=115, text="draft"), bad])["status"]
            self.assertEqual(status, "rejected")
        self.assertEqual(self.page.input_value("input"), "")

    def test_continuous_motion(self):
        result = self.act(op="drag", x=70, y=205, screen=0, to_x=470, to_y=205, duration_ms=360)
        self.assertEqual(result["status"], "applied")
        self.assertGreaterEqual(self.t.clock(), 350)
        positions = self.page.evaluate("events")
        self.assertGreater(len(positions), 5)
        self.assertEqual(positions[-1], 470)
        self.t.view = "v1"
        result = self.act(op="scroll", screen=0, x=460, y=300, dy=-10, duration_ms=500)
        self.assertEqual(result["status"], "applied")
        self.page.wait_for_timeout(100)
        self.assertGreater(self.page.evaluate("window.scrollY"), 0)
