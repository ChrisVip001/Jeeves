"""Real isolated AppKit window and ScreenCaptureKit, scripted decisions, no model."""

import base64
import json
from pathlib import Path
import selectors
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[3] / "target/desktop-fixture"
HELPER = ROOT / "JeevesControl.app/Contents/MacOS/JeevesControl"
PROOF = ROOT / "proof.json"


def run(mode):
    spoken = mode in ("voice-entry", "voice-edit", "voice-wait", "local-dictation", "background-voice")
    voice_cut = mode == "background-scroll-stop"
    if spoken or voice_cut or mode in ("speech", "review-speech", "voice-stop", "speech-mouse", "speech-point"):
        phrase = {"voice-stop": "暂停。", "background-scroll-stop": "暂停。", "voice-entry": "把会议改到周五下午三点半。"}
        subprocess.run(
            [
                "/usr/bin/say",
                "-v",
                "Tingting",
                "-o",
                str(ROOT / "correction.aiff"),
                phrase["voice-entry"] if spoken else phrase.get(mode, "等一下，保留周四，不要修改。"),
            ],
            check=True,
            timeout=15,
        )
    (ROOT / "case.txt").write_text(mode)
    PROOF.write_text("{}")
    with subprocess.Popen([HELPER], stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=0) as panel:

        def send(kind, **values):
            payload = json.dumps(dict(kind=kind, **values)).encode() + b"\n"
            panel.stdin.write(payload)

        def receive(kind):
            with selectors.DefaultSelector() as selector:
                selector.register(panel.stdout, selectors.EVENT_READ)
                if not selector.select(timeout=14):
                    raise TimeoutError((kind, PROOF.read_text()))
            line = panel.stdout.readline()
            if not line:
                raise RuntimeError((kind, PROOF.read_text()))
            obj = json.loads(line)
            assert kind is None or obj["kind"] == kind, (kind, obj.get("kind"), obj.get("reason"), PROOF.read_text())
            return obj

        def see(seq, version):
            send("observe", id=seq, version=version)
            frame = receive("result")
            assert len(frame.get("images", [])) in (1, 2), (frame.get("reason"), PROOF.read_text())
            image = base64.b64decode(frame["images"][0].split(",")[1])
            assert image.startswith(b"\xff\xd8") and len(image) > 1500
            (ROOT / f"{mode}-{seq}.jpg").write_bytes(image)
            return frame

        def act(seq, view, op, **args):
            send("act", id=seq, version=version, data=dict(op=op, view=view["view"], **args))

        def click(seq, view, invite):
            image = view["info"]["screens"][0]
            act(
                seq,
                view,
                "click",
                screen=0,
                x=round(image["width"] * 404 / 520),
                y=round(image["height"] * (210 if invite else 251) / 310),
                confirm=False,
            )

        def proof():
            return json.loads(PROOF.read_text())

        def result(expected):
            item = receive("result")
            assert item["status"] == expected, (item.get("reason"), proof())
            return item

        def interrupted_receipt(status, reset):
            # Input stops synchronously. The pause notice and the pending
            # receipt can reach the main queue in either order.
            messages = [receive(None), receive(None)]
            by_kind = {m["kind"]: m for m in messages}
            assert set(by_kind) == {"result", "pause"}, messages
            assert by_kind["pause"]["reset"] is reset and by_kind["pause"]["version"] > version
            item = by_kind["result"]
            assert item["version"] == version and item["id"] == 2 and item["status"] == status, item
            return item

        def stopped():
            assert panel.wait(timeout=6) == 0
            final = proof()
            assert "failed" not in final, final
            return final

        def take_over(seq, frame):
            receive("pause")
            result("rejected")
            correction = receive("input")
            if "speech" in mode:
                print("Offline speech:", correction["text"])
                assert "不要" in correction["text"] and "周四" in correction["text"]
            # Replay the real old envelope after resuming. Even its original
            # view must be unusable, including when no approval was displayed.
            act(seq, frame, "type", text="周五 15:30")
            result("rejected")
            return correction["version"]

        try:
            send("open", protocol=1, model="Local scripted verification", destination="No network")
            if mode == "local-dictation":
                assert panel.wait(timeout=16) == 0
                assert proof().get("previewOnly") and proof()["exitVersion"] == 0, proof()
                assert panel.stdout.read() == b"", "Preview must not send even an opening handshake"
                print("Local preview heard the script with no share, request or draft replacement.")
                return
            ready = receive("ready")
            assert ready["control"] == (mode != "guide")
            assert ready["background"] == mode.startswith("background")
            if spoken or mode.startswith("partial-"):
                receive("pause")
            if mode == "voice-edit":
                assert receive("pause")["reset"]
            instruction = receive("input")
            assert "周五" in instruction["text"], instruction
            if mode == "voice-edit":
                assert instruction["text"] == "校对后改成周五 15:30" and proof()["editable"]
            version = instruction["version"]
            first = see(1, version)
            if mode in ("motion", "background-motion"):
                assert first.get("motion", {}).get("scope") and not first["motion"]["frames"], (
                    first["info"].get("thumbnail_reference_only"), first["info"]["screens"],
                    "motion" in first, proof())
                start = time.monotonic()
                act(2, first, "wait", duration_ms=2500, note="等待下一次变化")
                receipt = result("observed")
                ms = round((time.monotonic() - start) * 1000)
                thumbnail = first["info"].get("thumbnail_reference_only", False)
                assert first["motion"]["thumbnail"] == thumbnail
                expected = "New thumbnail. Reference only." if thumbnail else "New frame."
                assert ms < 2450 and receipt["reason"] == expected, (ms, receipt)
                time.sleep(1.6)  # Let the real window change while no observation is requested.
                after = see(3, version)
                motion = after["motion"]
                assert first["motion"]["scope"] == motion["scope"]
                assert first["images"][0] != after["images"][0]
                changes = motion["frames"]
                times = [f["ms"] for f in changes]
                assert times == sorted(set(times)) and all(t < motion["now"] for t in times)
                assert len({f["image"] for f in changes}) >= 3, times
                assert all(f["image"].startswith("data:image/jpeg;base64,") for f in changes)
                if thumbnail:
                    screen = after["info"]["screens"][0]
                    assert screen["time_ms"] == 0 and max(times) < screen["still_requested_ms"]
                    assert "pointer" not in after["info"]
                send("answer", version=version, text="完成")
                final = stopped()
                assert final["clearedMotion"] and final["edits"] == final["clicks"] == final["sends"] == 0
                if mode.startswith("background"):
                    assert final["foregroundIntact"] and final["collapsed"] and not final["restored"]
                print(mode, len(changes), "earlier frames, wake after", ms, "ms, scope cleared",
                      "stills" if thumbnail else "stream", flush=True)
                return
            if mode in ("drag", "drag-interrupt"):
                screen = first["info"]["screens"][0]
                scale = screen["width"] / 520
                y = round(screen["height"] - 149 * scale)
                act(2, first, "drag", screen=0, x=round(73 * scale), y=y,
                    to_x=round(363 * scale), to_y=y, duration_ms=560)
                cut = mode.endswith("-interrupt")
                trace = interrupted_receipt("unknown", True) if cut else result("applied")
                elapsed = trace["submitted_ms"] - trace["first_submitted_ms"]
                panel.stdin.close()
                final = stopped()
                assert final["held"] == 1 and final["clicks"] == final["edits"] == 0, final
                kinds, xs = zip(*final["drag"])
                # kCGEventLeftMouseDown, LeftMouseDragged and LeftMouseUp.
                assert kinds == (1,) + (6,) * (len(xs) - 2) + (2,), kinds
                assert all(x < y for x, y in zip(xs[:-2], xs[1:-1])), xs
                if cut:
                    assert 1 < trace["dispatches"] < 36 and 0 < elapsed < 390, trace
                    assert xs[0] == xs[-1] and len(xs) == trace["dispatches"] + 1, xs
                else:
                    assert trace["dispatches"] == len(xs) == 37 and 545 <= elapsed <= 715, trace
                    assert xs[-1] == xs[-2] and abs(xs[-1] - xs[0] - 290) <= 1, xs
                print(mode, len(xs), "intercepted native events, one release,", elapsed, "ms", flush=True)
                return
            if "scroll" in mode:
                screen = first["info"]["screens"][0]
                target = dict(screen=0, x=screen["width"] // 2, y=screen["height"] // 2)
                if mode.startswith("background-scroll"):
                    areas = [c for c in first["info"]["window_controls"] if c["role"] == "AXScrollArea"]
                    assert len(areas) == 1 and areas[0].get("scroll") == 0, first["info"]
                    target = dict(control=areas[0]["control"])
                act(2, first, "scroll", dy=-20, duration_ms=1500 if voice_cut else 540, **target)
                cut = mode == "scroll-interrupt" or voice_cut
                trace = interrupted_receipt("applied", not voice_cut) if cut else result("applied")
                elapsed = trace["submitted_ms"] - trace["first_submitted_ms"]
                if cut:
                    assert 0 < elapsed < (1100 if voice_cut else 380) and 1 < trace["dispatches"] < 20, trace
                    assert "of -20" in trace["reason"], trace
                    if voice_cut:
                        assert receive("pause")["reset"]
                    panel.stdin.close()
                else:
                    assert 510 <= elapsed <= 680 and trace["dispatches"] == 20, trace
                    assert trace["fresh"], trace
                    if mode == "background-scroll":
                        view = see(3, version)
                        assert any(c.get("scroll", 0) > 0 for c in view["info"]["window_controls"])
                        send("reveal")
                    send("answer", version=version, text="已核对")
                final = stopped()
                assert final["displacements"] > 1 and final["offset"] > 0, final
                if mode == "background-scroll":
                    assert final["foregroundIntact"] and final["restored"]
                if voice_cut:
                    assert final["stillCollapsed"] and final["otherAppEdits"] > 1, final
                    assert panel.stdout.read() == b"", "Spoken stop must not start a model turn"
                print(mode, trace["dispatches"], "events,", elapsed, "ms,", final["offset"], "points", flush=True)
                return
            background_form = mode in ("background-many", "background-drift")
            if mode.startswith("sequence") or mode == "serial-many" or background_form:
                screen = first["info"]["screens"][0]

                def target(x, y):
                    return {"screen": 0, "x": round(x * screen["width"] / 520),
                            "y": round(screen["height"] - y * screen["width"] / 520)}

                many = mode.endswith("-many") or background_form
                steps = [{"op": "type", "text": "周五 15:30", **target(185, 149)},
                         {"op": "click", **target(404, 102 if mode == "sequence-risk" else 58)}]
                if background_form:
                    controls = {c["label"]: c["control"] for c in first["info"]["window_controls"]}
                    assert all(f"条目 {i}" in controls for i in range(1, 7)), controls
                    steps = [{"op": "type", "text": f"草稿 {i}", "control": controls[f"条目 {i}"]}
                             for i in range(1, 7)]
                elif many:
                    steps = [{"op": "type", "text": f"草稿 {i + 1}", **target(172, 193 - 32 * i)}
                             for i in range(6)]
                if mode == "sequence-duplicate":
                    steps[1] = steps[0]
                if mode.startswith("sequence-zoom") or mode == "sequence-save-twice":
                    steps = [steps[1]] * (4 if mode.startswith("sequence-zoom") else 2)
                blocked = mode in ("sequence-risk", "sequence-duplicate", "sequence-save-twice")
                cut = mode in ("sequence-interrupt", "sequence-drift", "background-drift", "sequence-zoom-drift")
                if mode == "serial-many":
                    receipts = []
                    view = first
                    for i, step in enumerate(steps):
                        if i:
                            view = see(i * 2 + 1, version)
                            screen = view["info"]["screens"][0]
                            step.update(target(172, 193 - 32 * i))
                        act(i * 2 + 2, view, **step)
                        receipts.append(result("applied"))
                else:
                    act(2, first, "sequence", steps=steps)
                    if mode == "sequence-interrupt":
                        assert receive("pause")["reset"]
                    response = result("rejected" if blocked else "applied")
                    receipts = response.get("steps", [])
                    expected = 0 if blocked else 1 if cut else len(steps)
                    assert len(receipts) == expected, response
                    if mode != "sequence-interrupt":
                        act(3, first, "type", text="周五 15:30")
                        result("rejected")
                if receipts:
                    assert all(r["status"] == "applied" and not r["reviewed"] for r in receipts)
                    for a, b in zip(receipts, receipts[1:]):
                        sample = a.get("frame_ms", a.get("still_requested_ms"))
                        assert a["submitted_ms"] <= sample <= b["submitted_ms"], receipts
                    dt = receipts[-1]["submitted_ms"] - receipts[0]["submitted_ms"]
                    print(f"{mode}: {len(receipts)} writes from first to last in {dt} ms", flush=True)
                if mode == "sequence-interrupt":
                    panel.stdin.close()
                else:
                    if background_form:
                        send("reveal")
                    send("answer", version=version, text="已核对")
                final = stopped()
                assert final["held"] == final["sends"] == 0, final
                if background_form:
                    assert final["foregroundIntact"] and final["otherAppEdits"] >= 1 and final["restored"], final
                if mode == "sequence-zoom":
                    assert final["clicks"] == 4 and final["edits"] == 0, final
                elif mode == "sequence-zoom-drift":
                    assert final["retargeted"] and final["clicks"] == 1 and final["edits"] == 0, final
                elif mode == "background-drift":
                    assert final["entries"] == ["草稿 1", "保留外部修改", "", "", "", ""], final
                elif many:
                    assert final["entries"] == [s["text"] for s in steps], final
                else:
                    assert final["clicks"] == int(not blocked and not cut), final
                    assert final["field"] == ("周四 09:00" if blocked else "周五 15:30"), final
                print(mode, "passed", flush=True)
                return
            if mode in ("background", "background-immediate", "background-voice"):
                assert first["info"].get("background_window") and "foreground" not in first["info"]
                assert "pointer" not in json.dumps(first["info"]) and "前台独立输入" not in str(first["info"])
                act(2, first, "type", text="周五 15:30")
                edit = result("applied")
                assert edit["fresh"]
                if spoken:
                    assert "dictation" in first["info"] and "spoken" in edit
                    print(mode, "end to scripted input ms", edit["first_submitted_ms"] - edit["spoken"]["end_ms"])
                view = see(3, version)
                labels = {c["label"]: c["control"] for c in view["info"]["window_controls"]}
                assert "保存草稿" in labels, labels
                if not spoken:
                    act(4, view, "click", control=labels["保存草稿"])
                    result("applied")
                    view = see(5, version)
                act(6, view, "key", key="return")
                assert "background" in result("rejected")["reason"].lower()
                send("reveal")
                send("answer", version=version, text="完成")
                final = stopped()
                assert all(final[k] for k in (
                    "foregroundIntact", "covered", "collapsed", "restored", "targetTookOver")), final
                assert final["field"] == "周五 15:30" and final["edits"] == 1 and final["clicks"] == int(not spoken)
                assert final["sends"] == final["held"] == 0
                print(mode, "covered window, no global keys, restored, foreground edits",
                      final["otherAppEdits"], flush=True)
                return
            if mode in ("normal", "continuous"):
                field = first["info"]["focused_editable_field"]
                assert field["role"] == "AXTextField" and field.get("empty", False) is False, field
                assert set(field) <= {"role", "empty"}, field
                screen = first["info"]["screens"][0]
                assert screen["sequence"] > 0 and 0 < screen["time_ms"] <= screen["received_ms"], screen
            if mode == "guide":
                assert "focused_editable_field" not in first["info"]
            if mode.startswith("partial-"):
                assert instruction["speech"] == "partial" and "然后" not in instruction["text"]
                if mode == "partial-risk":
                    click(2, first, True)
                    assert "unfinished" in result("rejected")["reason"]
                    act(4, see(3, version), "type", text="周五 15:30", confirm=True)
                    assert "unfinished" in result("rejected")["reason"]
                    act(6, see(5, version), "key", key="return")
                    assert "unfinished" in result("rejected")["reason"]
                    panel.stdin.close()
                else:
                    act(2, first, "type", text="周五 15:30")
                    receive("pause")
                    result("rejected")
                    if mode == "partial-stop":
                        assert receive("pause")["reset"]
                    if mode == "partial-revise":
                        revised = receive("input")
                        assert revised["speech"] == "complete" and "周六" in revised["text"]
                        act(3, first, "type", text="周五 15:30")
                        result("rejected")
                        version = revised["version"]
                        act(5, see(4, version), "type", text="周六 14:00")
                        result("applied")
                        send("answer", version=version, text="已核对")
                final = stopped()
                assert final["clicks"] == final["held"] == final["sends"] == 0, final
                revised = mode == "partial-revise"
                assert final["edits"] == int(revised) and final["field"] == ("周六 14:00" if revised else "周四 09:00")
                assert panel.stdout.read() == b"", "Unexpected late instruction"
                print(f"{mode}: stale or sensitive effect blocked, edits={final['edits']}, no approvals", flush=True)
                return
            if mode == "followup":
                assert "指给我" in instruction["text"]
                act(2, first, "point", screen=0, x=265, y=322)
                result("observed")
                see(3, version)
                send("answer", version=version, text="日期在这里。")
                change = receive("input")
                assert change["version"] > version and "帮我改" in change["text"]
                act(4, first, "type", text="周五 15:30")
                result("rejected")
                version = change["version"]
                act(6, see(5, version), "type", text="周五 15:30")
                result("applied")
                see(7, version)
                send("answer", version=version, text="已改到周五下午三点半。")
                final = stopped()
                assert final["pointed"] and final["proposals"] == 1 and final["held"] == 0, final
                assert final["edits"] == 1 and final["field"] == "周五 15:30", final
                print("followup: pointed, then edited in the same share without a second grant", flush=True)
                return
            if mode in ("insert-return", "return-drift"):
                act(2, first, "insert", text="上午")
                assert "read back" in result("applied")["reason"]
                latest = see(3, version)
                assert proof()["field"] == "周四上午 09:00" and proof()["held"] == 0, proof()
                act(4, latest, "key", key="return", confirm=False)
                changed = mode == "return-drift"
                result("rejected" if changed else "applied")
                see(5, version)
                send("answer", version=version, text="检查完成")
                final = stopped()
                assert final["held"] == 1 and final["sends"] == int(not changed), final
                assert final["field"] == ("周一 08:45" if changed else "周四上午 09:00"), final
                print(f"{mode} checked insertion, one review, Return events={final['sends']}", flush=True)
                return
            requested = mode in ("close", "consent", "request")
            act(2, first, "type", text="周五 15:30", **({"confirm": True} if requested else {}))
            if mode in ("close", "consent"):
                result("rejected")
                final = stopped()
                assert final["held"] == 1 and final["edits"] == final["clicks"] == 0, final
                if mode == "consent":
                    assert final["blockedAutomatedConsent"]
                print(f"{mode}: rejected outstanding preview, no input dispatched", flush=True)
                return
            if mode in ("voice-stop", "speech-mouse"):
                receive("pause")
                if mode == "speech-mouse":
                    receive("pause")
                    assert not proof()["hearingAfterPointer"]
                result("rejected")
                if mode == "voice-stop":
                    assert receive("pause")["reset"]
                final = stopped()
                assert final["held"] == final["edits"] == final["sends"] == 0, final
                if mode == "speech-mouse" and "lateCaptionBlocked" in final:
                    assert final["lateCaptionBlocked"] and "spoken" not in final, final
                else:
                    word = "暂停" if mode == "voice-stop" else "周四"
                    assert word in final["spoken"], final
                assert panel.stdout.read() == b"", "A stop or takeover must not start another model turn"
                print(f"{mode}: paused locally, no new request", flush=True)
                return
            interrupted = mode in ("interrupt", "mouse", "speech", "speech-point")
            if interrupted:
                version = take_over(3, first)
                if mode == "speech-point":
                    assert proof()["hearingAfterPointer"]
            elif mode in ("drift", "switch", "guide"):
                result("rejected")
            else:
                receipt = result("applied")
                assert "read back" in receipt["reason"]
                if mode in ("voice-entry", "voice-wait"):
                    stages = receipt["spoken"]
                    timeline = [stages[k] for k in ("end_ms", "transcribed_ms", "view_sent_ms", "decision_ms")]
                    timeline.append(receipt["first_submitted_ms"])
                    assert timeline == sorted(timeline) and receipt["dispatches"] == 1, receipt
                    deltas = [b - a for a, b in zip(timeline, timeline[1:])]
                    print(mode, "speech end to first input ms", timeline[-1] - timeline[0],
                          "transcribe/view/script/dispatch", deltas, "view work", proof()["viewWorkMs"], flush=True)
                    assert deltas[0] >= (790 if mode == "voice-wait" else 425), timeline
                if mode == "voice-edit":
                    assert "spoken" not in receipt and "dictation" not in first["info"]
                if mode in ("normal", "continuous"):
                    assert receipt["fresh"] and receipt["frame_ms"] >= receipt["submitted_ms"], receipt
                    assert receipt["target_changed"], receipt
                    print(f"{mode}: target sample {receipt['frame_ms'] - receipt['submitted_ms']} ms after dispatch")
            if mode == "switch":
                send("observe", id=4, version=version)
                assert "images" not in result("rejected")
            else:
                latest = see(4, version)
            if mode == "guide":
                act(5, latest, "point", screen=0, x=100, y=100)
                result("observed")
                see(6, version)
            if mode == "retarget":
                click(5, latest, False)
                result("rejected")
                see(6, version)
                assert proof()["retargeted"] and proof()["proposals"] == 2
            if mode in ("button", "continuous", "repaint"):
                click(5, latest, False)
                result("applied")
                latest = see(6, version)
                assert proof()["held"] == 0
            if mode == "repaint":
                assert proof()["repainted"], proof()
            if mode == "continuous":
                act(7, latest, "type", text="周六 14:00")
                result("applied")
                latest = see(8, version)
                assert proof()["held"] == 0
                click(9, latest, True)
                result("applied")
                latest = see(10, version)
                assert proof()["held"] == 1
                click(11, latest, True)
                result("rejected")
                receive("pause")
                final = stopped()
                assert final["proposals"] == 5 and final["held"] == 2 and final["sends"] == 1, final
                assert final["edits"] == 2 and final["clicks"] == 1 and final["field"] == "周六 14:00", final
                print(
                    "continuous: 3 automatic edits/clicks, send reviewed once, next send declined, 1 simulated send",
                    flush=True,
                )
                return
            if mode in ("layout", "review-speech", "review-interrupt", "denied"):
                click(5, latest, True)
                if mode.startswith("review-"):
                    version = take_over(6, latest)
                elif mode == "denied":
                    result("rejected")
                    receive("pause")
                    final = stopped()
                    assert final["held"] == 1 and final["sends"] == 0, final
                    print("denied: send blocked even with confirm=false", flush=True)
                    return
                else:
                    result("applied")
                see(7, version)
            send("answer", version=version, text="已把会议改到周五下午 3:30。")
            final = stopped()
            assert final["stage"] == "answer", final
            if mode == "layout":
                assert final["scaledDisplayChecked"]
            untouched = interrupted or mode in ("switch", "guide")
            expected = "周四 09:00" if untouched else "周五 15:30"
            assert final["field"] == ("周一 08:45" if mode == "drift" else expected), final
            assert final["switched"] == (mode == "switch"), final
            assert final["edits"] == int(not untouched), final
            assert final["clicks"] == int(mode in ("button", "repaint")) and final["sends"] == int(mode == "layout"), final
            assert final["held"] == int(requested or mode == "layout" or mode.startswith("review-")), final
            print(
                f"{mode}: {final['field']}, edits={final['edits']}, clicks={final['clicks']}, reviews={final['held']}",
                flush=True,
            )
        finally:
            panel.stdin.close()
            if panel.poll() is None:
                try:
                    panel.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    panel.terminate()
            (ROOT / "case.txt").write_text("normal")


if __name__ == "__main__":
    for scenario in sys.argv[1:] or (
        "local-dictation",
        "motion",
        "background-motion",
        "voice-entry",
        "voice-wait",
        "voice-edit",
        "speech-point",
        "background",
        "background-immediate",
        "background-scroll",
        "background-voice",
        "background-scroll-stop",
        "background-many",
        "background-drift",
        "sequence",
        "sequence-risk",
        "sequence-duplicate",
        "sequence-zoom",
        "sequence-zoom-drift",
        "sequence-save-twice",
        "sequence-drift",
        "sequence-interrupt",
        "sequence-many",
        "serial-many",
        "scroll",
        "scroll-interrupt",
        "drag",
        "drag-interrupt",
        "partial-revise",
        "partial-risk",
        "partial-takeover",
        "partial-stop",
        "followup",
        "continuous",
        "insert-return",
        "return-drift",
        "retarget",
        "repaint",
        "button",
        "denied",
        "request",
        "interrupt",
        "mouse",
        "review-interrupt",
        "drift",
        "switch",
        "guide",
        "close",
        "consent",
        "notification",
    ):
        run(scenario)
