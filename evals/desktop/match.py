"""Unprivileged player process for the public, offline Arena.
Only the host owns credentials. Never inspect the game state during play.
"""
import asyncio
import base64
import contextlib
import hashlib
import json
from pathlib import Path
import re
import sys
import time

from playwright.async_api import async_playwright

GAMES = "cups penguin that chorus foley stop studio courier festival duet desk mask robot".split()
WIDTH, HEIGHT = 1280, 800
PIPE = sys.stdout
READER = None


def emit(**msg):
    print(json.dumps(msg, separators=(",", ":"), ensure_ascii=False), file=PIPE, flush=True)


async def incoming():
    global READER
    if READER is None:
        stream = asyncio.StreamReader(limit=256 * 1024)
        await asyncio.get_running_loop().connect_read_pipe(
            lambda: asyncio.StreamReaderProtocol(stream), sys.stdin.buffer)
        READER = stream
    line = await READER.readline()
    if not line:
        raise EOFError("Host disconnected")
    return json.loads(line)


def uri(image):
    return "data:image/jpeg;base64," + base64.b64encode(image).decode("ascii")


async def prepare(page, root, game):
    if game not in GAMES:
        raise ValueError("Use only public tasks")
    page.set_default_timeout(9000)
    if game == "cups":
        await page.goto((root / "cups.html").as_uri() + "?lang=en&role=agent")
        await page.click("#btnSettings")
        await page.click('#modes [data-v="ladder"]')
        await page.click('#segSeed [data-v="official"]')
        await page.click("#btnCloseSettings")
    else:
        await page.goto((root / "index.html").as_uri() + "?lang=en")
        await page.click(f'[href="#{game}"]')
        await page.click("#choose")
        for group, value in (("role", "agent"), ("mode", "ladder"), ("level", "1"),
                             ("seedMode", "official")):
            await page.click(f'#{group} [data-value="{value}"]')
        await page.click("#save")
    await page.click("#agentGuide")
    prompt = await page.input_value("#prompt")
    await page.click("#guideClose" if game == "cups" else "#close")
    if "start" not in prompt.lower() or not prompt.isascii() and not re.search(r"[a-z]{4}", prompt):
        raise ValueError("Missing public English instructions")
    await page.mouse.move(5, 5)
    await page.wait_for_timeout(230)
    return prompt


async def new_page(browser):
    return await browser.new_page(offline=True, accept_downloads=True, locale="en-US",
                                  viewport={"width": WIDTH, "height": HEIGHT})


async def probe(browser, spec):
    """Model selection on static public menu screens. Never plays a scored round."""
    results = []
    for num, game in enumerate(spec["screens"], 1):
        page = await new_page(browser)
        await prepare(page, Path(spec["arena"]), game)
        picture = await page.screenshot(type="jpeg", quality=76)
        box = await page.locator("#btnStart" if game == "cups" else "#start").bounding_box()
        await page.close()
        prompt = "Click the main Start button. Return only click X Y, with X and Y as integer pixels in the 1280x800 image. Origin top left."
        messages = [dict(role="system", content="Use only visible screen pixels for GUI actions."),
                    dict(role="user", content=[dict(type="text", text=prompt),
                                              dict(type="image_url", image_url={"url": uri(picture)})])]
        emit(kind="generate", id=num, messages=messages, effort="none")
        parts = []
        while True:
            item = await incoming()
            if item["kind"] != "delta":
                break
            parts.append(item["text"])
        if item["kind"] == "failed":
            results.append(dict(game=game, failed=True))
            break
        assert item["id"] == num and item["kind"] == "result"
        m = re.fullmatch(r"click\s+(\d+)\s+(\d+)", item["text"].strip())
        hit = bool(m and box and
                   box["x"] <= int(m[1]) < box["x"] + box["width"] and
                   box["y"] <= int(m[2]) < box["y"] + box["height"])
        results.append(dict(game=game, hit=hit, streamed="".join(parts) == item["text"],
                            hash=hashlib.sha256(picture).hexdigest(), **item["stats"]))
    return {"screens": results}


async def run(path, spec):
    hello = await incoming()
    assert (hello["kind"], hello["model"], hello["protocol"]) == ("open", spec["model"], 1)
    assert not hello.get("pending")
    granted = time.monotonic()
    if spec.get("preconnect"):
        emit(kind="granted", protocol=1)
    async with async_playwright() as pw:
        browser = await pw.chromium.launch(args=["--enable-unsafe-swiftshader", "--mute-audio"])
        if spec["arm"] == "probe":
            result = await probe(browser, spec)
        else:
            from viewport import play
            result = await play(browser, path.parent, spec, granted)
        await browser.close()
    (path.parent / "trial.json").write_text(json.dumps(result, indent=2, ensure_ascii=False))
    if spec["arm"] != "jeeves":
        emit(kind="end")


if __name__ == "__main__":
    # Only framed messages travel on the original stdout. Keep third-party
    # library diagnostics and automatic model loading away from this pipe.
    sys.modules["match"] = sys.modules[__name__]
    location = Path(sys.argv[1]).resolve()
    with contextlib.redirect_stdout(sys.stderr):
        asyncio.run(run(location, json.loads(location.read_text())))
