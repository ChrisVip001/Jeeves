"""Pixel/audio adapter for the public MiniSkydive Arena. Never reads game state.

Only setup, visible instructions and final JSON download use UI selectors.
During play the model receives screenshots, a pointer and the decoded output
of the page audio. It decides when to start and how to play. No clock control.
"""
import base64
import hashlib
import io
import json
import select
from collections import deque
import sys
import time
from pathlib import Path

from PIL import Image
from playwright.sync_api import sync_playwright
from sound import Sound
from context_frames import changed, luma, speech_frames

GAMES = "cups penguin that chorus foley stop studio courier festival duet desk mask robot".split()
WIDTH, HEIGHT = 1366, 768
ROOT = Path(__file__).resolve().parents[2]


def configure(page, root, game):
    assert game in GAMES
    page.set_default_timeout(5000)
    if game == "cups":
        page.goto((root / "cups.html").as_uri() + "?lang=zh&role=agent")
        page.click("#btnSettings")
        page.click('#modes [data-v="drill"]')
        page.click('#levelChips [data-l="1"]')
        page.click('#segSeed [data-v="official"]')
        page.click("#btnCloseSettings")
    else:
        page.goto((root / "index.html").as_uri() + "?lang=zh")
        page.click(f'[href="#{game}"]')
        page.click("#choose")
        for name, value in (("role", "agent"), ("mode", "single"),
                            ("level", "1"), ("seedMode", "official")):
            page.click(f'#{name} [data-value="{value}"]')
        page.click("#save")
    page.click("#agentGuide")
    prompt = page.input_value("#prompt")
    page.click("#guideClose" if game == "cups" else "#close")
    assert "开始" in prompt and "屏幕" in prompt
    return prompt


def new_page(browser):
    return browser.new_page(offline=True, accept_downloads=True, locale="zh-CN",
                            viewport={"width": WIDTH, "height": HEIGHT})


def guides(root):
    with sync_playwright() as pw:
        browser = pw.chromium.launch(args=["--enable-unsafe-swiftshader"])
        for game in GAMES:
            page = new_page(browser)
            prompt = configure(page, root, game)
            print(game, " ".join(prompt.split()), flush=True)
            page.close()
        browser.close()


def uri(image):
    return "data:image/jpeg;base64," + base64.b64encode(image).decode("ascii")


def jpeg(image, quality=74):
    buf = io.BytesIO()
    image.save(buf, "JPEG", quality=quality)
    return buf.getvalue()


def patch_at(image, x, y):
    region = (x - 20, y - 12, x + 21, y + 13)
    return Image.open(io.BytesIO(image)).crop(region).tobytes()


def emit(**event):
    print(json.dumps(event, ensure_ascii=False), flush=True)


def receive():
    event = json.loads(sys.stdin.readline())
    if event["kind"] == "open":
        assert event["protocol"] == 1 and event["model"] == "gpt-6.1-terra"
        assert not event.get("pending")
    return event


def keys(name):
    codes = dict(return_="Enter", delete="Backspace", space="Space", tab="Tab", escape="Escape")
    codes.update({key: "Arrow" + key.title() for key in ("left", "right", "up", "down")})
    if name == "return":
        return codes["return_"]
    if len(name) == 1 and name in "abcdefghijklmnopqrstuvwxyz0123456789":
        return name
    return codes[name]


class Trial:
    def __init__(self, page, spec, directory):
        self.page = page
        self.game, self.arm = spec["game"], spec["arm"]
        self.onset_only = spec.get("onset_only", False)
        self.directory = directory
        self.start = time.monotonic()
        self.sound = Sound(page, self.clock)
        self.actions, self.views = [], []
        self.pointer = [0, 0]
        self.history = deque(maxlen=13)
        self.pin = self.prior = self.current = None
        self.last_context = None
        self.context_uses = 0
        self.zoom = None
        self.answer = None
        self.view = ""
        self.onsets = self.sequence = self.skipped = 0
        self.done = page.locator("#results.show #rDownload" if self.game == "cups"
                                 else ".result #download")
        self.started = None
        self.settled = None
        self.last_sample = -500
        self.exit = "deadline"
        self.prompt = configure(page, Path(spec["arena"]), self.game)
        self.start = time.monotonic()

    def clock(self):
        return round((time.monotonic() - self.start) * 1000)

    def sample(self):
        # Sample the unmodified visible viewport. A frame never supplies any
        # authority other than the current view id and its own pixel bounds.
        before = self.clock()
        image = self.page.screenshot(type="jpeg", quality=79)
        now = self.clock()
        self.sequence += 1
        self.last_sample = now
        preview = Image.open(io.BytesIO(image))
        preview.thumbnail((512, 512))
        tiny = jpeg(preview, 63)
        if self.history and tiny == self.history[-1][1]:
            self.skipped += 1
            tiny = self.history[-1][1]
        self.history.append(((before + now) // 2, tiny, list(self.pointer)))
        if len(self.sound.onsets) != self.onsets:
            self.onsets = len(self.sound.onsets)
            when = self.sound.onsets[-1]
            self.last_context = None
            self.context_uses = 0
            if self.onset_only:
                self.pin = min(self.history, key=lambda item: abs(item[0] - when))
                if abs(self.pin[0] - when) > 350:
                    self.pin = None
            else:
                self.pin, self.prior = speech_frames(self.history, when)
        return image, tiny, before, now

    def observe(self, item):
        img, tiny, sample, now = self.sample()
        self.current = img
        frames = [uri(img)]
        info = {"screens": [{"screen": 0, "width": WIDTH, "height": HEIGHT,
                             "sequence": self.sequence, "time_ms": sample,
                             "received_ms": now, "origin": [0, 0]}],
                "time_ms": now, "pointer": {"screen": 0, "xy": self.pointer},
                "page_audio": {"source": "live on-device Chinese captions and sound measurements",
                               "state": "listening" if self.sound.blocks else "ready",
                               "last_audible_ms": max(0, self.sound.last) or None},
                **self.sound.info()}
        if self.pin is not None and self.arm == "adaptive":
            stamp, jpg, pointer = self.pin
            recent = next(reversed(self.sound.captions.values()), {})
            ttl = 12000 if self.prior is not None else 6500
            if (0 <= now - stamp <= ttl and recent.get("onset_ms") is not None
                    and (self.last_context is None or changed(tiny, self.last_context))
                    and abs(recent["onset_ms"] - stamp) <= 350):
                reuse = tiny == jpg
                info["speech_onset_reference_only"] = {
                    "screen": 0, "frame_ms": stamp, "image_index": 0 if reuse else len(frames),
                    "pointer": pointer, "pointer_space": "current screen"}
                if not reuse:
                    frames.append(uri(jpg))
                if self.prior is not None:
                    before, earlier, xy = self.prior
                    info["before_speech_reference_only"] = {
                        "screen": 0, "sample_ms": before,
                        "image_index": 0 if tiny == earlier else len(frames),
                        "pointer": xy, "pointer_space": "current screen"}
                    if tiny != earlier:
                        frames.append(uri(earlier))
                self.context_uses += 1
                if self.prior is None or self.context_uses >= 3:
                    self.pin = self.prior = None
                else:
                    self.last_context = luma(tiny)
        if self.zoom:
            x, y = self.zoom
            box = max(0, x - 260), max(0, y - 180), min(WIDTH, x + 260), min(HEIGHT, y + 180)
            info["detail_only"] = {"screen": 0, "image_index": len(frames), "origin": box[:2]}
            frames.append(uri(jpeg(Image.open(io.BytesIO(img)).crop(box), 88)))
            self.zoom = None
        self.view = "v" + str(item["id"])
        self.views.append({"start": sample, "end": now, "images": len(frames),
                           "captions": len(info.get("page_audio_zh", [])),
                           "prior": "before_speech_reference_only" in info,
                           "bytes": sum(map(len, frames))})
        emit(kind="result", version=1, id=item["id"], view=self.view, images=frames, info=info)

    def motion(self, data, xy):
        dragging = data["op"] == "drag"
        lines = data.get("dy", 0)
        duration = data.get("duration_ms", 216 if dragging else 240 if abs(lines) > 12 else 0)
        count = max(1, duration // 16) if dragging else min(abs(lines), 1 + duration // 16)
        page = self.page
        page.mouse.move(*xy)
        self.pointer = list(xy)
        if dragging:
            page.mouse.down()
        start = self.clock()
        previous = 0
        try:
            for i in range(1, count + 1):
                fraction = i / count if dragging else (i - 1) / max(1, count - 1)
                due = start + round(fraction * duration)
                self.pump(max(0, due - self.clock()))
                if self.clock() - due > 150 or self.done.is_visible():
                    return "Motion stopped early. Check the view."
                if dragging:
                    self.pointer = [round(a + (data[k] - a) * fraction)
                                    for a, k in zip(xy, ("to_x", "to_y"))]
                    page.mouse.move(*self.pointer)
                else:
                    sent = int(lines * i / count)
                    page.mouse.wheel(0, -(sent - previous) * 55)
                    previous = sent
        finally:
            if dragging:
                page.mouse.up()
        return "Dispatched to the page"

    def targeted(self, data):
        if "x" in data:
            self.pointer = [data["x"], data["y"]]
            self.page.mouse.click(*self.pointer)
        if data["op"] == "type":
            self.page.keyboard.press("Meta+a")
        if data["op"] != "click":
            self.page.keyboard.type(data["text"], delay=12)

    def sequence_input(self, data):
        steps = data["steps"]
        seen = set()
        if not 2 <= len(steps) <= 6:
            return "rejected", "Invalid length"
        for step in steps:
            xy = step.get("x"), step.get("y")
            if (step["op"] not in ("click", "type") or "confirm" in step or "view" in step
                    or step.get("screen") != 0 or xy in seen or None in xy
                    or not (0 <= xy[0] < WIDTH and 0 <= xy[1] < HEIGHT)):
                return "rejected", "Invalid sequence target"
            seen.add(xy)
        # No DOM controls or game state. Verify each viewport patch against
        # the original observation, including the first one after inference.
        self.view = ""
        image = self.sample()[0]
        for step in steps:
            x, y = step["x"], step["y"]
            if self.done.is_visible() or patch_at(self.current, x, y) != patch_at(image, x, y):
                break
            self.targeted(step)
            sent = self.clock()
            self.pump(16)
            image, _, stamp, _ = self.sample()
            self.prefix.append(dict(op=step["op"], status="applied", reviewed=False,
                                    submitted_ms=sent, fresh=stamp > sent, frame_ms=stamp))
            if stamp <= sent:
                break
        if not self.prefix:
            return "rejected", "Target changed before dispatch."
        if len(self.prefix) != len(steps):
            return "applied", "Remaining steps not sent. Check the view."
        return "applied", "Dispatched to the page"

    def perform(self, data):
        page = self.page
        op = data["op"]
        if not self.view or data["view"] != self.view or data.get("screen", 0) != 0:
            return "rejected", "Expired view"
        if op not in ("observe", "wait") and not self.onset_only:
            self.pin = self.prior = None
        if data.get("confirm") or op == "activate":
            return "rejected", "Confined to this offline viewport. No approvals."
        for prefix in ("", "to_"):
            if not (0 <= data.get(prefix + "x", 0) < WIDTH and
                    0 <= data.get(prefix + "y", 0) < HEIGHT):
                return "rejected", "Outside viewport"
        xy = data.get("x"), data.get("y")
        if op == "wait":
            # Keep the browser and audio callbacks running. Never pause the game.
            self.pump(400)
        elif op == "zoom":
            self.zoom = xy
        elif op in ("observe", "point"):
            pass
        elif op == "sequence":
            return self.sequence_input(data)
        elif op in ("click", "type", "insert"):
            self.targeted(data)
        elif op in ("drag", "scroll"):
            self.view = ""
            return "applied", self.motion(data, xy)
        elif op == "key":
            page.keyboard.press(keys(data["key"]))
        else:
            return "rejected", "Unsupported input"
        if op in ("observe", "wait", "zoom", "point"):
            return "observed", "New observation requested"
        self.view = ""
        self.pump(165)
        return "applied", "Dispatched to the page"

    def pump(self, ms):
        until = self.clock() + ms
        while self.clock() < until:
            self.page.wait_for_timeout(max(0, min(50, until - self.clock())))
            self.sound.drain()
            if self.clock() - self.last_sample > 180:
                self.sample()

    def act(self, item):
        dispatched = self.clock()
        self.prefix = []
        status, reason = self.perform(item["data"])
        evidence = {}
        if self.prefix:
            evidence = {**self.prefix[-1], "steps": self.prefix,
                        "first_submitted_ms": self.prefix[0]["submitted_ms"],
                        "dispatches": len(self.prefix)}
            del evidence["op"], evidence["status"]
        elif status == "applied" and item["data"]["op"] == "click":
            after, _, stamp, _ = self.sample()
            x, y = self.pointer
            evidence = dict(fresh=stamp > dispatched, reviewed=False,
                            target_changed=patch_at(after, x, y) != patch_at(self.current, x, y))
        self.actions.append({"start": dispatched, "end": self.clock(),
                             "op": item["data"]["op"], "status": status, **evidence})
        emit(kind="result", id=item["id"], version=1, reason=reason, status=status, **evidence)

    def finish(self):
        self.settled = self.clock()
        self.exit = "scored"
        with self.page.expect_download(timeout=5000) as event:
            self.done.click()
        event.value.save_as(self.directory / "official.json")

    def run(self):
        assert receive()["kind"] == "open"
        emit(kind="ready", protocol=1, control=True)
        emit(kind="input", version=1, text=self.prompt)
        # No actions once final results are visible. Drain a request racing
        # the end screen, so the host never loses an action receipt.
        while self.clock() < 185_000:
            self.pump(35)
            if self.actions and self.done.is_visible():
                self.finish()
                break
            if self.answer is not None:
                if self.started is None or self.clock() > self.started + 145_000:
                    break
                continue
            if not select.select([sys.stdin], [], [], 0)[0]:
                continue
            item = receive()
            if item["kind"] == "observe":
                self.observe(item)
            elif item["kind"] == "act":
                if self.done.is_visible():
                    emit(kind="result", version=1, id=item["id"], status="rejected",
                         reason="The trial is over")
                    self.finish()
                    break
                self.act(item)
                if self.started is None:
                    button = "#btnStart" if self.game == "cups" else "#start"
                    if not self.page.locator(button).is_visible():
                        self.started = self.actions[-1]["start"]
            elif item["kind"] in ("answer", "unknown"):
                self.answer = {"kind": item["kind"], "ms": self.clock(),
                               "usage": item.get("usage"), "text": item.get("text", "")[:350]}
                self.exit = item["kind"]
                if item["kind"] == "unknown":
                    break
            else:
                raise ValueError("Unexpected host message")
        if self.answer is None:
            emit(kind="pause", version=2, reset=True)
            until = self.clock() + 700
            while self.clock() < until:
                if select.select([sys.stdin], [], [], .05)[0]:
                    item = receive()
                    if "id" in item:
                        emit(kind="result", version=1, id=item["id"], status="rejected",
                             reason="The trial is over")
        self.report()

    def report(self):
        result = {"game": self.game, "arm": self.arm, "stage": self.exit,
                  "prompt_sha256": hashlib.sha256(self.prompt.encode()).hexdigest(),
                  "started": self.started, "settled": self.settled, "answer": self.answer,
                  "views": self.views, "actions": self.actions, "deduplicated": self.skipped,
                  "elapsed_ms": self.clock(), "audio_blocks": self.sound.blocks,
                  "voiced_blocks": self.sound.voiced, "captions": len(self.sound.captions)}
        (self.directory / "trial.json").write_text(json.dumps(result, ensure_ascii=False, indent=2))


def main(path):
    spec = json.loads(path.read_text())
    with sync_playwright() as pw:
        browser = pw.chromium.launch(args=["--enable-unsafe-swiftshader"])
        page = new_page(browser)
        trial = Trial(page, spec, path.parent)
        try:
            trial.run()
        finally:
            page.close()
            trial.sound.close()
            browser.close()


if __name__ == "__main__":
    if sys.argv[1] == "--guides":
        guides(Path(sys.argv[2]))
    else:
        main(Path(sys.argv[1]))
