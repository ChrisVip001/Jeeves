"""Shared, local speech recognition for an offline tab's output, never the microphone."""
import asyncio
import base64
import time
import numpy as np

from sound import MIX
from tones import Tones


class Playback:
    def __init__(self, config, clock):
        from skydive_agent.audio.asr import LocalSenseVoiceASR
        from skydive_agent.audio.vad import make_vad
        self.now = clock
        self.asr = LocalSenseVoiceASR(config.asr, auto_download=False)
        self.vad = make_vad(config.vad)
        self.events = asyncio.Queue()
        self.tones = Tones()
        self.pending = bytearray()
        self.origin = None
        self.last_sample = None
        self.late = self.reordered = 0
        self.tone_event = asyncio.Event()
        self.caption_event = asyncio.Event()
        self.captions = {}
        self.onsets = []
        self.blocks = self.voiced = 0
        self.last = -1000

    async def attach(self, page):
        await self.asr.prewarm()
        await page.expose_function("playbackBlock", self.hear)
        await page.add_init_script(script=MIX)

    async def synchronize(self, page):
        start = time.monotonic()
        tick = await page.evaluate("() => performance.now()")
        self.origin = tick + (time.monotonic() - start) * 500

    async def hear(self, block):
        if self.origin is None:
            return
        arrival = self.now()
        end = block["playedAt"] - self.origin
        if not arrival - 2000 <= end <= arrival + 150:
            end = arrival
        # Muted Chromium still renders ahead of the output device. Neither
        # contestant may see that lookahead or use it to schedule an input.
        if end > arrival:
            await asyncio.sleep((end - arrival) / 1000)
        if self.last_sample is not None and end <= self.last_sample:
            self.reordered += 1
            return
        self.blocks += 1
        self.last = self.now()
        self.late = max(self.late, round(self.last - end))
        self.last_sample = end
        if block["rms"] > 0.01265:
            self.voiced += 1
        samples = np.frombuffer(base64.b64decode(block["data"]), dtype="<f4")
        audio = np.interp(np.arange(0, len(samples), block["rate"] / 16000),
                          np.arange(len(samples)), samples)
        previous = self.tones.notes[-1] if self.tones.notes else None
        self.tones.feed(audio, end)
        if self.tones.notes and self.tones.notes[-1] != previous:
            self.tone_event.set()
        # Feed one 32 ms VAD frame at a time so pre-roll is subtracted
        # from the actual voice sample, independent of callback batching.
        self.pending.extend((np.clip(audio, -1, 1) * 32767).astype("<i2").tobytes())
        while len(self.pending) >= 1024:
            chunk = bytes(self.pending[:1024])
            del self.pending[:1024]
            self.receive(chunk, end - len(self.pending) / 32)

    def receive(self, pcm, end):
        for event in self.vad.feed(pcm):
            if event.kind == "speech_start":
                self.onsets.append(max(0, round(end - event.duration_ms)))
            elif event.kind in ("speech_partial", "speech_end"):
                self.events.put_nowait((len(self.onsets), event))

    async def listen(self):
        while True:
            try:
                index, event = await asyncio.wait_for(self.events.get(), 0.15)
            except asyncio.TimeoutError:
                if self.vad.in_speech and self.now() - self.last >= 150:
                    self.receive(bytes(4800), self.now())
                continue
            final = event.kind == "speech_end"
            if not final and not self.events.empty():
                continue
            result = await self.asr.transcribe(event.pcm, 16000)
            text = result.text.strip()[:500]
            if final and not text and self.captions.pop(index, None) is not None:
                self.caption_event.set()
            if text:
                self.captions[index] = dict(at=self.onsets[index - 1], text=text,
                                             final=final, decoded=self.now())
                self.caption_event.set()

    def context(self):
        now = self.now()
        recent = [s for s in self.tones.notes if now - s[0] < 15000][-32:]
        captions = [c for c in list(self.captions.values())[-5:] if now - c["decoded"] < 15000]
        data = {}
        if self.onsets and self.vad.in_speech:
            data["speaking_since_ms"] = self.onsets[-1]
        if captions:
            data["speech_ms"] = captions
        if recent:
            data["notes_ms_midi"] = recent
        return data
