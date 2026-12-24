"""Controlled real-time match. Only the fixture sees setup and download selectors."""
import asyncio
from collections import deque
import dataclasses
import hashlib
import io
import json
from pathlib import Path
import sys
import tempfile
import time

import numpy as np
from PIL import Image

from controls import Controls
from match import WIDTH, HEIGHT, new_page, prepare
from playback import Playback


@dataclasses.dataclass(frozen=True)
class Frame:
    seq: int
    ms: int
    ts: float
    jpeg: bytes
    diff: float


class Tab:
    def __init__(self, page, config):
        self.page = page
        self.clock = time.monotonic()
        self.config = config
        self.current = self.reference = None
        self.seq = self.max_gap = 0
        self.interval = 0.085
        self.ring = deque(maxlen=200)
        self.playback = Playback(config, self.now)
        self.controls = Controls(self)
        self.frame_event = asyncio.Condition()
        self.end = asyncio.Event()
        self.on_frame = None
        self.views = []
        self.notes = []
        self.started = self.stopped = None

    def now(self):
        return round((time.monotonic() - self.clock) * 1000)

    async def sample(self):
        while not self.end.is_set():
            t = time.monotonic()
            ms, ts = self.now(), time.time()
            data = await self.page.screenshot(type="jpeg", quality=76)
            picture = Image.open(io.BytesIO(data))
            if picture.size != (WIDTH, HEIGHT):
                raise ValueError("Unexpected screen size")
            picture.draft("L", (96, 60))
            small = np.asarray(picture.convert("L").resize((96, 60)), dtype=np.int16)
            delta = 1.0 if self.reference is None else float(np.mean(abs(small - self.reference) >= 16))
            self.seq += 1
            if delta >= 0.0035:
                self.reference = small
            if self.current and data == self.current.jpeg:
                data = self.current.jpeg
            if self.current:
                self.max_gap = max(self.max_gap, ms - self.current.ms)
            self.current = Frame(self.seq, ms, ts, data, delta)
            self.ring.append(self.current)
            if self.seq % 600 == 0:
                print(f"elapsed={ms} frames={self.seq} gap={self.max_gap}ms "
                      f"audio_blocks={self.playback.blocks} inputs={len(self.controls.log)}", flush=True)
            if self.on_frame:
                self.on_frame(self.current)
            async with self.frame_event:
                self.frame_event.notify_all()
            await asyncio.sleep(max(0, t + self.interval - time.monotonic()))

    async def fresh(self, after):
        async with self.frame_event:
            await asyncio.wait_for(self.frame_event.wait_for(
                lambda: self.end.is_set() or (self.current and self.current.ms > after)), 2)
        return self.current

    async def watch(self, button, download):
        # Observe only the disappearance of Start and the final export control.
        # No score, scene, event log, timing or other DOM data reach a controller.
        while self.now() < 1000000:
            if self.started is None:
                if not await button.is_visible():
                    self.started = self.now()
                elif self.now() > 60000:
                    return "no_start"
            elif await download.is_visible():
                return "scored"
            await asyncio.sleep(0.105)
        return "timeout"

    async def match(self, agent, button, download, calibrate=False):
        await self.playback.synchronize(self.page)
        self.clock = time.monotonic()
        workers = [asyncio.create_task(self.sample()), asyncio.create_task(self.playback.listen())]
        watcher = asyncio.create_task(asyncio.sleep(40, "calibration") if calibrate
                                      else self.watch(button, download))
        player = None
        try:
            await self.fresh(-1)
            player = asyncio.create_task(agent.run())
            while True:
                pending = workers + [watcher]
                if not self.stopped:
                    pending.append(player)
                ready, _ = await asyncio.wait(pending, return_when=asyncio.FIRST_COMPLETED)
                for job in workers:
                    if job in ready:
                        await job
                        raise RuntimeError("Stopped collecting observations")
                if player in ready:
                    self.stopped = dict(t=self.now(), reason=await player)
                if calibrate and self.stopped:
                    return "calibration"
                if watcher in ready:
                    return await watcher
        finally:
            self.end.set()
            async with self.frame_event:
                self.frame_event.notify_all()
            if player:
                await agent.close()
                if not player.done():
                    player.cancel()
                await asyncio.gather(player, return_exceptions=True)
            await self.controls.release()
            for task in workers + [watcher]:
                task.cancel()
            await asyncio.gather(*workers, watcher, return_exceptions=True)

    def report(self, stage, prompt):
        return dict(stage=stage, started=self.started, stopped=self.stopped, elapsed=self.now(),
                    prompt_sha=hashlib.sha256(prompt.encode()).hexdigest(),
                    frames=self.seq, max_frame_gap_ms=self.max_gap, page_audio_blocks=self.playback.blocks,
                    voiced=self.playback.voiced, captions=list(self.playback.captions.values()),
                    max_audio_lag_ms=self.playback.late, reordered=self.playback.reordered,
                    notes_ms_midi=list(self.playback.tones.notes),
                    actions=self.controls.log, views=self.views, notes=self.notes)


def configuration(spec, history):
    root = Path(spec["mini"])
    sys.path.insert(0, str(root / "src"))
    from skydive_agent.config import load_config
    if (root / ".env.local").exists():
        raise ValueError("Use a clean public archive")
    cfg = load_config(root / "config.toml")
    cfg.asr.local_model_dir = str(root / "voice")
    cfg.asr.language = "en"
    cfg.llm.model = spec["model"]
    cfg.context.runs_dir = history
    cfg.context.persistent_desktop_memory = cfg.context.restore_recent_memory = False
    cfg.agent.allow_slow_bash = cfg.agent.auto_capture_screen = cfg.agent.virtual_cursor = False
    cfg.agent.max_steps_per_task = max(cfg.agent.max_steps_per_task, spec["limit"])
    return cfg


async def play(browser, directory, spec, granted=None):
    page = await new_page(browser)
    game = spec["game"]
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="arena-") as history:
        tab = Tab(page, configuration(spec, history))
        # The public Cups guide allows only screen, mouse and number keys.
        if game != "cups":
            await tab.playback.attach(page)
        prompt = await prepare(page, Path(spec["arena"]), game)
        start = page.locator("#btnStart" if game == "cups" else "#start")
        done = page.locator("#results.show #rDownload" if game == "cups" else ".result #download")
        await start.wait_for(state="visible")
        if spec["arm"] == "mini":
            from mini import Mini
            controller = Mini(tab, prompt)
        elif spec["arm"] == "jeeves":
            from player import Jeeves
            controller = Jeeves(tab, prompt)
        else:
            raise ValueError("Unknown player")
        result = await tab.match(controller, start, done, spec.get("calibrate", False))
        report = tab.report(result, prompt)
        if spec.get("opening"):
            # Observe the existing public start control only after both
            # controller and sensors have stopped. Never feed this back.
            if result != "calibration":
                raise ValueError("Expected an unscored opening diagnostic")
            report["started_from_menu"] = not await start.is_visible()
        if granted is not None:
            report.update(grant_to_ready_ms=round((tab.clock - granted) * 1000))
        report.update(chromium=browser.version, language="en", resolution=[WIDTH, HEIGHT],
                      interval_ms=round(tab.interval * 1000), model=spec["model"],
                      asr=tab.playback.asr.name, vad=tab.playback.vad.backend_name)
        if result == "scored":
            async with page.expect_download() as event:
                await done.click()
            path = directory / "official.json"
            await (await event.value).save_as(path)
            from score import validate
            report.update(validate(game, json.loads(path.read_text())))
    await page.close()
    return report
