"""Panel adapter for the real Jeeves host. No policy, planning, or game logic."""
import asyncio
import io
from collections import deque

from PIL import Image

from match import emit, incoming, uri, WIDTH, HEIGHT


def translate(op, a):
    if op in ("click", "move", "down", "up"):
        return ("mouse_" + op if op in ("up", "down") else op), dict(x=a[0], y=a[1])
    if op == "drag":
        return op, dict(x1=a[0], y1=a[1], x2=a[2], y2=a[3])
    if op == "stroke":
        return op, dict(points=list(zip(a[::2], a[1::2])))
    if op == "scroll":
        return op, dict(x=a[0], y=a[1], dx=a[2], dy=a[3])
    if op == "press":
        return op, dict(keys=[a[0]], **({"ms": a[1]} if len(a) == 2 else {}))
    if op == "type":
        return op, dict(text=a[0])
    raise ValueError("Unknown gesture")


class Jeeves:
    def __init__(self, tab, prompt):
        self.tab, self.prompt = tab, prompt
        self.motion = deque(maxlen=128)
        self.view = self.seen = None
        self.working = False

    def changed(self, f):
        if f.diff < 0.0035:
            return
        image = Image.open(io.BytesIO(f.jpeg))
        image.draft("RGB", (480, 300))
        image.thumbnail((480, 300))
        out = io.BytesIO()
        image.save(out, "JPEG", quality=65)
        self.motion.append(dict(ms=f.ms, image=uri(out.getvalue())))

    def observe(self, msg):
        frame = self.tab.current
        audio = self.tab.playback.context()
        self.tab.playback.caption_event.clear()
        events = self.tab.playback.onsets
        self.view, self.seen = "v" + str(msg["id"]), frame
        history = [f for f in self.motion if 0 < frame.ms - f["ms"] <= 15000]
        motion = dict(scope="tab", now=frame.ms, frames=history, onsets=events[-5:])
        info = dict(time_ms=frame.ms, pointer=self.tab.controls.xy, held=self.tab.controls.held,
                    width=WIDTH, height=HEIGHT, **audio)
        self.tab.views.append(dict(id=msg["id"], t=self.tab.now(), frame=frame.seq,
                                   pace=msg["data"]["pace"], history=len(history),
                                   speech=len(audio.get("speech_ms", []))))
        return dict(images=[uri(frame.jpeg)], view=self.view, info=info, motion=motion)

    async def cue(self, args):
        # This is a single, model-specified edge. It never reads time,
        # labels, state or key bindings from the page or its source.
        key, kind, *values = args
        audio = self.tab.playback
        armed = self.tab.now()
        record = dict(armed=armed, key=key, cue=kind, values=values)
        self.tab.notes.append(record)
        if kind == "color":
            x, y, hue = values

            def lit(frame):
                with Image.open(io.BytesIO(frame.jpeg)) as picture:
                    return audio.tones.lib.color(*picture.getpixel((x, y)), hue)

            frame = self.tab.current
            previous = lit(frame)
            while not self.tab.end.is_set():
                frame = await self.tab.fresh(frame.ms)
                active = lit(frame)
                if active and not previous and frame.ms > armed:
                    record["matched"] = frame.ms
                    break
                previous = active
        else:
            while not self.tab.end.is_set():
                audio.tone_event.clear()
                await audio.tone_event.wait()
                notes = audio.tones.notes
                if notes and notes[-1][0] > armed and audio.tones.matches(values, kind == "transpose"):
                    record["matched"] = notes[-1][0]
                    break
        if self.tab.end.is_set() or self.tab.now() - record["matched"] > 200:
            return None
        return record

    async def step(self, item):
        op, args = item["op"], item["args"]
        captured = self.seen.ms
        if op in ("wait", "observe"):
            if op == "wait":
                try:
                    await asyncio.wait_for(self.tab.playback.caption_event.wait(), args[0] / 1000)
                except asyncio.TimeoutError:
                    pass
            issued = self.tab.now()
        else:
            cue = None
            if op == "on":
                try:
                    cue = await asyncio.wait_for(self.cue(args), 8)
                except asyncio.TimeoutError:
                    pass
                if not cue:
                    return dict(status="rejected", reason="Cue expired. No key sent.")
                action = await self.tab.controls.apply("press", dict(keys=[args[0]]))
                cue["dispatch"] = action["t"]
            else:
                action = await self.tab.controls.apply(*translate(op, args))
            if "error" in action:
                return dict(status="rejected", reason=action["error"])
            issued = action["end"]
        after = issued
        if item.get("after_ms"):
            # Optional observation after the last real input. Retain the true
            # dispatch time and wait for evidence sampled after the pause.
            await asyncio.sleep(item["after_ms"] / 1000)
            after = self.tab.now()
        current = await self.tab.fresh(after)
        evidence = dict(op=op, submitted_ms=issued, reviewed=False, status="applied",
                        captured_ms=captured, frame_ms=current.ms, fresh=current.ms > issued)
        if op == "click":
            x, y = args[:2]
            def patch(f):
                return Image.open(io.BytesIO(f.jpeg)).crop((x - 18, y - 12, x + 19, y + 13)).tobytes()
            evidence.update(target_changed=patch(current) != patch(self.seen))
        self.seen = current
        return evidence

    async def act(self, data):
        if self.view is None or self.view != data["view"]:
            return dict(status="rejected", reason="Expired view")
        self.view = None
        if data["op"] != "sequence":
            receipt = await self.step(data)
            if data["op"] in ("wait", "observe"):
                receipt["status"] = "observed"
            return receipt
        prefix = []
        for item in data["steps"]:
            if self.tab.end.is_set():
                break
            result = await self.step(item)
            if result["status"] != "applied":
                break
            prefix.append(result)
            if not result["fresh"]:
                break
        if not prefix:
            return dict(status="rejected", reason="No step sent")
        return dict(status="applied", fresh=prefix[-1]["fresh"], steps=prefix,
                    first_submitted_ms=prefix[0]["submitted_ms"],
                    submitted_ms=prefix[-1]["submitted_ms"], frame_ms=prefix[-1]["frame_ms"],
                    dispatches=len(prefix))

    async def run(self):
        self.tab.on_frame = self.changed
        self.changed(self.tab.current)
        emit(kind="ready", protocol=1, control=True)
        emit(kind="input", version=1, text=self.prompt)
        while True:
            msg = await incoming()
            if msg["kind"] in ("answer", "unknown"):
                self.tab.notes.append(dict(t=self.tab.now(), answer=msg["text"][:450]))
                return msg["kind"]
            if msg["version"] != 1 or msg["kind"] not in ("observe", "act"):
                raise ValueError("Mismatched desktop request")
            self.working = True
            if self.tab.end.is_set():
                receipt = dict(status="rejected", reason="Trial over")
            elif msg["kind"] == "observe":
                receipt = self.observe(msg)
            else:
                receipt = await self.act(msg["data"])
            emit(kind="result", id=msg["id"], version=1, **receipt)
            self.working = False

    async def close(self):
        emit(kind="pause", version=2, reset=True)
        # Settle any already dispatched action before closing the pipe.
        for _ in range(150):
            await asyncio.sleep(0.02)
            if not self.working:
                break
