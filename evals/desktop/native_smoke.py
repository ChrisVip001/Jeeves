"""Exercise both real Apple apps locally without any model or network."""
import argparse
import base64
import json
import os
import re
import select
import subprocess
import time
from pathlib import Path


def idle():
    # Do not take the foreground while someone is typing into their own app.
    deadline = time.monotonic() + 240
    while time.monotonic() < deadline:
        info = subprocess.check_output(["/usr/sbin/ioreg", "-c", "IOHIDSystem", "-r", "-d", "1"])
        match = re.search(rb'"HIDIdleTime"\s*=\s*(\d+)', info)
        if match and int(match.group(1)) > 12_000_000_000:
            return
        time.sleep(1)
    raise RuntimeError("No quiet interval for an isolated window")


def run(root, app, seed, answer, text=None, arm="adaptive"):
    helper = root / "JeevesControl.app/Contents/MacOS/JeevesControl"
    proof = root / "proof.json"
    voice = arm in ("cold", "warm", "quick", "field")
    if voice:
        render_weekday(root)
    idle()
    print("Testing", app, seed, arm, flush=True)
    proof.write_text("{}")
    (root / "case.txt").write_text(f"mac-{app}-{seed}-{arm}-{os.getpid()}")
    with subprocess.Popen([helper], stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=0) as proc:
        def send(kind, **values):
            proc.stdin.write(json.dumps(dict(kind=kind, **values)).encode() + b"\n")

        def receive(kind):
            if not select.select([proc.stdout], [], [], 20)[0]:
                proc.stdin.close()
                raise TimeoutError((kind, proof.read_text()))
            line = proc.stdout.readline()
            if not line:
                raise RuntimeError((kind, proof.read_text()))
            obj = json.loads(line)
            assert obj["kind"] == kind, kind
            return obj

        def see(seq):
            opts = dict(field_instruction=instruction["text"]) if arm == "field" and seq == 1 else {}
            send("observe", id=seq, version=version, data=opts)
            item = receive("result")
            assert len(item.get("images", [])) in ((1, 2) if voice else (1,)), item.get("reason")
            return item

        send("open", protocol=1, model="gpt-6.1-terra", destination="本机测试")
        grant = receive("ready")
        assert grant["control"] == bool(text or app == "form")
        assert (grant.get("field_model") == "qwen3.5-0.8b") == (arm == "field")
        if voice:
            assert receive("pause")["reset"] is False
        instruction = receive("input")
        version = instruction["version"]
        if voice:
            assert instruction["text"] == "请把星期填成周五"
        else:
            assert version == 1
        view = see(1)
        if arm == "background":
            assert view["info"]["background_window"] and "pointer" not in view["info"]
            if app == "textedit":
                controls = view["info"]["window_controls"]
                original = {4: f"编号 {seed} 待核对", 5: f"蓝组 {seed} 9:00",
                            6: f"A-{seed}-east"}[seed % 10]
                assert any(c.get("visible_text", "").strip() == original
                           for c in controls), controls
            (root / f"{app}-covered-before.jpg").write_bytes(base64.b64decode(view["images"][0].split(",")[1]))
        if app == "form":
            screen = view["info"]["screens"][0]
            steps = [dict(op="type", text=f"草稿 {i+1}", screen=0, x=screen["width"] // 3,
                          y=round(screen["height"] - (193-32*i) * screen["width"]/520))
                     for i in range(6)]
            send("act", id=2, version=version, data=dict(view=view["view"], op="sequence", steps=steps))
            receipt = receive("result")
            assert receipt["status"] == "applied" and len(receipt["steps"]) == 6, receipt
            see(3)
        elif text:
            if arm == "field":
                actual = view.get("field_edit", {})
                assert actual.get("field") == "星期" and actual.get("value") == text, actual
                text = actual["value"]
            send("act", id=2, version=version, data=dict(view=view["view"], op="type", text=text))
            receipt = receive("result")
            assert receipt["status"] == "applied", receipt
            changed = see(3)
            assert "field_edit" not in changed
            if arm == "background":
                if app == "textedit":
                    controls = changed["info"]["window_controls"]
                    assert any(c.get("visible_text", "").strip() == text for c in controls), controls
                (root / f"{app}-covered-after.jpg").write_bytes(base64.b64decode(changed["images"][0].split(",")[1]))
        if arm == "background":
            send("reveal")
        send("answer", version=version, text=answer)
        assert proc.wait(timeout=10) == 0
    result = json.loads(proof.read_text())
    print(json.dumps(result, ensure_ascii=False), flush=True)
    if app in ("preview", "textedit"):
        assert result.get("testDocumentClosed"), "Test application or temporary document still open"
    assert result["passed"] and result["sameDocument"] and not result["denied"]
    if arm == "background":
        assert all(result[k] for k in ("foregroundIntact", "collapsed", "covered", "restored"))
        if text:
            assert result["targetTookOver"]
    if text:
        assert len(result["actions"]) == 1 and result["fieldMatched"]
    if voice:
        assert result["actions"][0]["spoken"]["end_ms"] < result["actions"][0]["first_submitted_ms"]
    return result


def render_weekday(root):
    subprocess.run(["/usr/bin/say", "-v", "Tingting", "-r", "188",
                    "-o", str(root / "weekday.aiff"), "请把星期填成周五。"], check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path, nargs="?",
                        default=Path(__file__).resolve().parents[2] / "target/desktop-fixture")
    parser.add_argument("--app", choices=["textedit", "preview", "calendar"])
    parser.add_argument("--arm", choices=["fixed", "adaptive", "background", "response", "field"], default="adaptive")
    ns = parser.parse_args()
    try:
        if ns.arm == "field":
            run(ns.root, "calendar", 5018, "完成", "周五", "field")
        elif ns.arm == "response":
            run(ns.root, "calendar", 5018, "完成", "周五", "warm")
            run(ns.root, "form", 6148, "6148", arm="form")
        elif ns.app in (None, "preview"):
            # 5820 -> codes rotated by 582 % 3, middle = 1000 + 7891.
            run(ns.root, "preview", 5820, "8891", arm=ns.arm)
        if ns.arm not in ("response", "field") and ns.app in (None, "textedit"):
            run(ns.root, "textedit", 4734, "4734", "编号 4734 已核对", ns.arm)
            if ns.arm == "background":
                run(ns.root, "textedit", 8655, "8655", "蓝组 8655 14:30", ns.arm)
                run(ns.root, "textedit", 2336, "2336", "A-2336-west", ns.arm)
        if ns.arm not in ("response", "field") and ns.app in (None, "calendar"):
            run(ns.root, "calendar", 3908, "3908", "周五 15:30", ns.arm)
    finally:
        (ns.root / "case.txt").write_text("normal")
