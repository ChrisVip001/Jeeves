"""Public-viewport sensor and timing checks without a model or any OS input."""
import asyncio
from collections import deque
import io
import unittest
from types import SimpleNamespace


class Media(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        try:
            import numpy as np
            from PIL import Image
        except ImportError:
            self.skipTest("Install the viewport dependencies")
        from tones import Tones
        self.tones = Tones()
        self.np = np

    async def test_final_pause_delays_observation_without_second_input(self):
        from player import Jeeves
        from unittest.mock import AsyncMock
        submit = AsyncMock(return_value=dict(t=100, end=115))
        sample = AsyncMock(return_value=SimpleNamespace(ms=304))
        tab = SimpleNamespace(controls=SimpleNamespace(apply=submit), now=lambda: 291, fresh=sample)
        player = Jeeves(tab, "")
        player.view, player.seen = "v1", SimpleNamespace(ms=51)
        command = dict(op="press", args=["a"], view="v1", after_ms=1)
        receipt = await player.act(command)
        self.assertEqual((receipt["submitted_ms"], receipt["frame_ms"]), (115, 304))
        self.assertEqual((await player.act(command))["status"], "rejected")
        submit.assert_awaited_once_with("press", {"keys": ["a"]})
        sample.assert_awaited_once_with(291)

    def test_mixed_audio_sustains_repeats_silence_and_transposition(self):
        np = self.np
        t = np.arange(3200) / 16000
        noise = np.random.default_rng(37).normal(0, 0.01, 3200)
        def note(midi):
            pitch = 440 * 2 ** ((midi - 69) / 12)
            return 0.2 * np.sin(2 * np.pi * t * pitch) + 0.04 * np.sin(2 * np.pi * 100 * t)
        pcm = np.concatenate([noise, note(64), note(64), note(67), noise, note(67), note(62)])
        for i in range(0, len(pcm), 341):
            part = pcm[i:i + 341]
            self.tones.feed(part, (i + len(part)) / 16)
        self.assertEqual([n for _, n in self.tones.notes], [64, 67, 67, 62])
        for (actual, _), expected in zip(self.tones.notes, [200, 600, 1000, 1200]):
            self.assertLessEqual(abs(actual - expected), 30)
        self.assertTrue(self.tones.matches([62, 65, 65, 60], True))
        self.assertFalse(self.tones.matches([62, 65, 65, 60], False))
        self.assertFalse(self.tones.matches([64, 67, 68, 62], True))
        self.assertFalse(self.tones.matches([], True))
        self.tones.feed(noise, 100)
        self.assertTrue(self.tones.matches([67, 62], False))
        self.tones.feed(note(65), 2000)
        self.assertEqual([n for _, n in self.tones.notes], [65])
        self.assertFalse(self.tones.matches([62, 65], False))

    def test_speech_and_tones_do_not_displace_each_other(self):
        from playback import Playback
        playback = Playback.__new__(Playback)
        playback.tones = self.tones
        playback.onsets = [950]
        playback.vad = SimpleNamespace(in_speech=True)
        self.tones.notes.append([100, 69])
        playback.captions = {0: dict(at=950, decoded=1450, text="heard", final=True)}
        playback.now = lambda: 1500
        data = playback.context()
        self.assertEqual(data["speaking_since_ms"], 950)
        self.assertIn("speech_ms", data)
        self.assertEqual(data["notes_ms_midi"], [[100, 69]])
        playback.now = lambda: 20000
        playback.vad.in_speech = False
        self.assertEqual(playback.context(), {})

    async def test_one_future_note_no_replay_or_ambiguous_key(self):
        from player import Jeeves
        audio = SimpleNamespace(tones=self.tones, tone_event=asyncio.Event())
        audio.tones.notes.extend([[300, 60], [750, 62]])
        ticks = [1000]
        tab = SimpleNamespace(now=lambda: ticks[0], notes=[], end=asyncio.Event(), playback=audio)
        player = Jeeves(tab, "")
        task = asyncio.create_task(player.cue(["x", "tune", 60, 62]))
        for at, note in ((750, None), (1200, 60), (1420, 61), (1600, 60), (1800, 62)):
            await asyncio.sleep(0)
            self.assertFalse(task.done())
            if note:
                audio.tones.notes.append([at, note])
                ticks[0] = at + 60
            audio.tone_event.set()
        result = await asyncio.wait_for(task, 0.25)
        self.assertEqual(result["matched"], 1800)
        self.assertEqual(len(tab.notes), 1)

    async def test_empty_final_retracts_incomplete_caption(self):
        from playback import Playback
        p = Playback.__new__(Playback)
        p.events = asyncio.Queue()
        p.caption_event = asyncio.Event()
        p.captions = {1: dict(text="undecided", final=False)}
        async def blank(*args):
            return SimpleNamespace(text="")
        p.asr = SimpleNamespace(transcribe=blank)
        p.events.put_nowait((1, SimpleNamespace(kind="speech_end", pcm=b"")))
        task = asyncio.create_task(p.listen())
        try:
            await asyncio.wait_for(p.caption_event.wait(), .1)
            self.assertEqual(p.captions, {})
        finally:
            task.cancel()
            await asyncio.gather(task, return_exceptions=True)

    async def test_color_requires_a_transition_after_arming(self):
        from player import Jeeves
        from PIL import Image
        def picture(ms, color):
            out = io.BytesIO()
            Image.new("RGB", (25, 25), color).save(out, "JPEG")
            return SimpleNamespace(ms=ms, jpeg=out.getvalue())
        frames = deque([picture(20, "red"), picture(40, "white"), picture(60, "red")])
        async def fresh(_):
            return frames.popleft()
        tab = SimpleNamespace(fresh=fresh, current=picture(1, "red"), notes=[], end=asyncio.Event(),
                              playback=SimpleNamespace(tones=self.tones), now=lambda: 15 if frames else 70)
        result = await Jeeves(tab, "").cue(["a", "color", 3, 3, 0])
        self.assertEqual(result["matched"], 60)
