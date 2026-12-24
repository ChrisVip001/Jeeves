"""Ports for upstream SkyDiveRuntime. All action parsing, memory, waits and
post-action reflection stay in the original checkout.
"""
import asyncio
import json

from match import WIDTH, HEIGHT, emit, incoming
from skydive_agent.agent.runtime import SkyDiveRuntime
from skydive_agent.llm.client import LLMCallResult
from skydive_agent.types import ActionResult, ScreenFrame, format_ts


class Relay:
    def __init__(self, tab):
        self.tab = tab
        self.last_usage = {}
        self.last_ttft_ms = None
        self.calls = 0
        self.failed = False

    async def stream(self, messages, effort):
        if self.tab.end.is_set() or self.failed:
            raise asyncio.CancelledError
        self.calls += 1
        seq = self.calls
        request = dict(kind="generate", id=seq, messages=messages, effort=effort)
        self.tab.views.append(dict(t=self.tab.now(), id=seq, effort=effort, frame=self.tab.seq,
                                   messages=len(messages)))
        # Only split the local envelope. The remote model still receives the
        # complete upstream multimodal context in a single request.
        body = json.dumps(request, separators=(",", ":"), ensure_ascii=False)
        size = 5 * 1024 * 1024
        if len(body) <= size:
            emit(**request)
        else:
            emit(kind="start", id=seq, parts=(len(body) + size - 1) // size)
            for index, start in enumerate(range(0, len(body), size)):
                emit(kind="chunk", id=seq, index=index, part=body[start:start + size])
        del body
        transcript = ""
        while True:
            event = await incoming()
            if event["id"] != seq:
                raise ValueError("Unpaired model reply")
            if event["kind"] == "delta":
                transcript += event["text"]
                yield event["text"]
            elif event["kind"] == "result":
                stats = event["stats"]
                self.last_usage = dict(prompt_tokens=stats["input"], completion_tokens=stats["output"],
                                       total_tokens=stats["input"] + stats["output"])
                self.last_ttft_ms = stats["first"]
                self.elapsed = stats["ms"]
                self.tab.views[-1].update(stats)
                # An HTTP fallback can produce final text in one piece. Never
                # execute an already emitted line twice, even on truncation.
                if not event["text"].startswith(transcript):
                    raise ValueError("Inconsistent stream")
                tail = event["text"][len(transcript):]
                if tail:
                    yield tail
                break
            else:
                self.failed = True
                raise RuntimeError("Inference stopped by the host")

    def stream_fast_action(self, messages):
        return self.stream(messages, "none")

    async def reflect_low_thinking(self, messages):
        text = "".join([part async for part in self.stream(messages, "low")])
        return LLMCallResult(content=text, elapsed_ms=self.elapsed,
                             ttft_ms=self.last_ttft_ms, usage=self.last_usage)


class Mini:
    def __init__(self, tab, prompt, llm=None):
        self.tab, self.prompt = tab, prompt
        self.llm = llm or Relay(tab)
        self.runtime = SkyDiveRuntime(tab.config, asr=tab.playback.asr, llm=self.llm,
                                      executor=self, frame_provider=self.frame,
                                      fresh_frame_provider=self.fresh)
        self.last = -500
        self.last_audio = {}
        self.activity = asyncio.Event()

    def frame(self, seq):
        f = self.tab.current
        return ScreenFrame(f.jpeg, WIDTH, HEIGHT, seq=seq, ts=f.ts)

    async def fresh(self, seq):
        await self.tab.fresh(self.tab.now())
        return self.frame(seq)

    def update(self, f):
        audio = self.tab.playback.context()
        speech = audio and audio != self.last_audio
        change = f.ms - self.last >= 85 and f.diff >= 0.0035
        # Forward each changed observation at the shared capture rate. No
        # extra timer delaying music on just one side of the comparison.
        if speech:
            self.last_audio = audio
            self.runtime.push_live_stream_update(
                speech=f"Page audio at {format_ts(f.ts)} (elapsed {f.ms} ms) " +
                       json.dumps(audio, separators=(",", ":")))
            self.activity.set()
        if change:
            self.last = f.ms
            # Avoid displacing spoken notes from the runtime's bounded buffer.
            self.runtime.push_live_stream_update(frame=self.frame(f.seq))
            self.activity.set()

    async def execute(self, cmd, frame):
        if cmd.verb in ("noop", "done", "say", "escalate"):
            return ActionResult(command=cmd)
        record = await self.tab.controls.apply(cmd.verb, cmd.args)
        return ActionResult(command=cmd, ok="error" not in record, error=record.get("error"),
                            elapsed_ms=record["end"] - record["t"])

    async def run(self):
        self.tab.on_frame = self.update
        result = await self.runtime.submit_text(self.prompt)
        while True:
            status = result["status"]
            self.tab.notes.append(dict(t=self.tab.now(), state=status, steps=len(result.get("steps", []))))
            if self.llm.failed:
                return "host_limit_or_failure"
            if status == "error":
                raise RuntimeError(result.get("error", "Upstream controller error"))
            # Keep the public runtime's idle screen watch available between
            # bursts. Never reissue a finished command or an unknown input.
            self.activity.clear()
            await self.activity.wait()
            await asyncio.sleep(self.tab.config.agent.watch_min_interval_s)
            if self.tab.end.is_set():
                return "end"
            result = await self.runtime.submit_screen_watch(
                self.frame(self.tab.seq), change_ratio=self.tab.current.diff, wait=True)

    async def close(self):
        self.tab.on_frame = None
        await self.runtime.aclose()
