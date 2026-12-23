"""Shared, local speech recognition for an offline tab's output, never the microphone."""
import asyncio
import base64
from collections import deque
import numpy as np

from sound import MIX


class Playback:
    def __init__(self, config, clock):
        from skydive_agent.audio.asr import LocalSenseVoiceASR
        from skydive_agent.audio.vad import make_vad
        self.now = clock
        self.asr = LocalSenseVoiceASR(config.asr, auto_download=False)
        self.vad = make_vad(config.vad)
        self.events = asyncio.Queue()
        self.tones = deque(maxlen=64)
        self.captions = {}
        self.onsets = []
        self.blocks = self.voiced = 0
        self.last = -1000

    async def attach(self, page):
        await self.asr.prewarm()
        await page.expose_function("playbackBlock", self.hear)
        await page.add_init_script(script=MIX)

    def hear(self, block):
        self.blocks += 1
        self.last = self.now()
        if block["rms"] > 0.01265:
            self.voiced += 1
            self.tones.append([self.last, block["crossingHz"]])
        samples = np.frombuffer(base64.b64decode(block["data"]), dtype="<f4")
        audio = np.interp(np.arange(0, len(samples), block["rate"] / 16000),
                          np.arange(len(samples)), samples)
        self.receive((np.clip(audio, -1, 1) * 32767).astype("<i2").tobytes())

    def receive(self, pcm):
        for event in self.vad.feed(pcm):
            if event.kind == "speech_start":
                self.onsets.append(max(0, self.now() - round(event.duration_ms)))
            elif event.kind in ("speech_partial", "speech_end"):
                self.events.put_nowait((len(self.onsets), event))

    async def listen(self):
        while True:
            try:
                index, event = await asyncio.wait_for(self.events.get(), 0.15)
            except asyncio.TimeoutError:
                if self.vad.in_speech and self.now() - self.last >= 150:
                    self.receive(bytes(4800))
                continue
            final = event.kind == "speech_end"
            if not final and not self.events.empty():
                continue
            result = await self.asr.transcribe(event.pcm, 16000)
            text = result.text.strip()[:500]
            if text:
                self.captions[index] = dict(at=self.onsets[index - 1], text=text,
                                             final=final, decoded=self.now())

    def context(self):
        recent = [s for s in self.tones if self.now() - s[0] < 4800]
        captions = [c for c in list(self.captions.values())[-5:] if self.now() - c["decoded"] < 15000]
        if captions:
            return {"speech_ms": captions}
        if recent:
            return {"sound_ms_approx_crossings_hz": recent[::2]}
        return {}
