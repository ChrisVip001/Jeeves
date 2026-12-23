"""The same bounded pointer & keyboard actuator for both controllers. No OS input."""
import asyncio
import math

from match import WIDTH, HEIGHT


def key(name):
    names = {"return": "Enter", "enter": "Enter", "delete": "Backspace", "backspace": "Backspace",
             "space": "Space", "tab": "Tab", "escape": "Escape", "shift": "Shift"}
    for direction in ("left", "right", "up", "down"):
        names[direction] = names["arrow" + direction] = "Arrow" + direction.title()
    name = name.lower()
    if len(name) == 1 and name in "abcdefghijklmnopqrstuvwxyz0123456789.-=,;/[]":
        return name
    if name not in names:
        raise ValueError("Unsupported key")
    return names[name]


def point(x, y):
    if type(x) is not int or type(y) is not int or not (0 <= x < WIDTH and 0 <= y < HEIGHT):
        raise ValueError("Point outside viewport")
    return x, y


def curve(args):
    count = min(72, max(12, int(args["segments"])))
    rx, ry = (args["r"], args["r"]) if "r" in args else (args["rx"], args["ry"])
    angle = math.radians(args.get("angle", 0))
    points = []
    for n in range(count + 1):
        x = rx * math.cos(n * math.tau / count)
        y = ry * math.sin(n * math.tau / count)
        points.append(point(round(args["cx"] + x * math.cos(angle) - y * math.sin(angle)),
                            round(args["cy"] + x * math.sin(angle) + y * math.cos(angle))))
    return points


def pointer_path(verb, args):
    if verb == "drag":
        return [point(args["x1"], args["y1"]), point(args["x2"], args["y2"])]
    if verb in ("ellipse", "circle"):
        return curve(args)
    if not 2 <= len(args["points"]) <= 96:
        raise ValueError("Invalid stroke length")
    return [point(*p) for p in args["points"]]


class Controls:
    def __init__(self, tab):
        self.tab = tab
        self.xy = (5, 5)
        self.held = False
        self.log = []
        self.lock = asyncio.Lock()

    async def apply(self, verb, args):
        async with self.lock:
            record = dict(t=self.tab.now(), frame=self.tab.current.seq, verb=verb, args=args)
            self.log.append(record)
            try:
                if self.tab.end.is_set():
                    raise ValueError("Trial over")
                await self.send(verb, args)
            except (ValueError, KeyError, TypeError, IndexError, OverflowError) as e:
                record["error"] = str(e)[:140]
            record["end"] = self.tab.now()
            return record

    async def move(self, xy, count=1):
        await self.tab.page.mouse.move(*xy, steps=count)
        self.xy = xy

    async def send(self, verb, args):
        mouse, keyboard = self.tab.page.mouse, self.tab.page.keyboard
        if verb in ("press", "hotkey"):
            keys = [key(k) for k in args["keys"]]
            if len(keys) == 1 or (len(keys) == 2 and keys[0] == "Shift"):
                if "ms" in args:
                    if not 0 <= args["ms"] <= 2500:
                        raise ValueError("Invalid key duration")
                    await keyboard.press("+".join(keys), delay=args["ms"])
                else:
                    await keyboard.press("+".join(keys))
                return
        if verb == "type":
            s = args["text"]
            if not isinstance(s, str) or not 1 <= len(s) <= 2048 or not s.isprintable():
                raise ValueError("Single line text only")
            return await keyboard.type(s)
        if verb in ("click", "double_click", "right_click", "mouse_up", "mouse_down",
                    "move", "scroll"):
            xy = point(args["x"], args["y"])
            if verb == "move":
                return await self.move(xy)
            if verb == "mouse_up" and self.held:
                await self.move(xy)
                await mouse.up()
                self.held = False
                return
            if self.held:
                raise ValueError("Release the pointer first")
            if verb == "mouse_down":
                await self.move(xy)
                await mouse.down()
                self.held = True
                return
            if verb == "scroll":
                if max(abs(args["dx"]), abs(args["dy"])) > 4096:
                    raise ValueError("Scroll too far")
                await self.move(xy)
                return await mouse.wheel(args["dx"], args["dy"])
            if verb in ("click", "double_click", "right_click"):
                button = "right" if verb == "right_click" else args.get("button", "left")
                if button not in ("left", "right", "middle"):
                    raise ValueError("Invalid mouse button")
                await mouse.click(*xy, button=button, click_count=2 if verb == "double_click" else 1)
                self.xy = xy
                return
        if verb in ("drag", "stroke", "circle", "ellipse") and not self.held:
            path = pointer_path(verb, args)
            await self.move(path[0])
            await mouse.down()
            try:
                count = max(1, 12 // (len(path) - 1))
                for p in path[1:]:
                    await self.move(p, count)
            finally:
                await mouse.up()
            return
        raise ValueError("Unsupported in isolated viewport")

    async def release(self):
        async with self.lock:
            if self.held:
                await self.tab.page.mouse.up()
                self.held = False
