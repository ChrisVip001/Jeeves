#!/usr/bin/env python3
"""Exercise one real worker and the Feishu HTTP adapter against an isolated receiver."""

import asyncio
import hashlib
import importlib.util
import json
import sqlite3
import tempfile
import threading
import time
from contextlib import closing
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("recovery", ROOT / "scripts/smoke-recovery.py")
recovery = importlib.util.module_from_spec(spec)
spec.loader.exec_module(recovery)
BODY = "请核对本期交接清单。"
TO = "oc_inventory"
MID = "om_received"


class Receiver(ThreadingHTTPServer):
    def __init__(self, case):
        super().__init__(("127.0.0.1", 0), Handler)
        self.case = case
        self.log = []
        self.hold = threading.Event()
        self.release = threading.Event()


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def reply(self, packet):
        raw = json.dumps(packet).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        try:
            self.wfile.write(raw)
        except ConnectionError:
            pass

    def gate(self, case):
        if self.server.case == case and not self.server.release.is_set():
            self.server.hold.set()
            assert self.server.release.wait(30)

    def do_POST(self):
        data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if self.path.endswith("/internal"):
            self.gate("before-post")
            self.reply({"code": 0, "tenant_access_token": "fixture"})
            return
        self.server.log.append(("POST", self.path, data))
        assert self.path == "/open-apis/im/v1/messages?receive_id_type=chat_id"
        assert self.headers["Authorization"] == "Bearer fixture"
        self.gate("after-post")
        if self.server.case == "redirect-post":
            self.send_response(307)
            self.send_header("Location", "/unexpected")
            self.end_headers()
            return
        if self.server.case != "lost-reply":
            self.reply({"code": 0, "data": {"message_id": MID}})

    def do_GET(self):
        self.server.log.append(("GET", self.path))
        assert self.path == "/open-apis/im/v1/messages/" + MID
        self.gate("after-id")
        if self.server.case == "lost-readback":
            return
        packet = next(row[2] for row in self.server.log if row[0] == "POST")
        item = {"message_id": MID, "msg_type": packet["msg_type"], "chat_id": packet["receive_id"],
                "body": {"content": packet["content"]}}
        if self.server.case == "wrong-body":
            item["body"]["content"] = json.dumps({"text": "different"})
        self.reply({"code": 0, "data": {"items": [item]}})


async def exercise(home, remote):
    case = remote.case
    config = dict(app_id="cli_fixture", app_secret="env:JEEVES_RECOVERY_TEST_KEY",
                  base_url=f"http://127.0.0.1:{remote.server_port}", receive_id_type="chat_id",
                  live=True, allow_recipients=[TO])
    config_file = home / "connectors.json"
    config_file.write_text(json.dumps({"feishu": config}))
    db = home / "state.db"

    def query(sql, *args):
        with closing(sqlite3.connect(db)) as con:
            return con.execute(sql, args).fetchall()

    def duplicate_tick():
        with closing(sqlite3.connect(db)) as con:
            con.execute("UPDATE responsibilities SET next_due_ms=? WHERE id='inventory'", (due,))
            con.commit()

    async def start():
        return await recovery.App.start(ROOT / "target/debug/jeeves", home, home, approval="on-request")

    async def row_until(test):
        async def poll():
            while True:
                rows = (await app.request("responsibility/reports", {"id": "inventory"}))["reports"]
                if rows and test(rows[0]):
                    return rows[0]
                await asyncio.sleep(.05)
        return await asyncio.wait_for(poll(), 15)

    async def answer(allow):
        row = await row_until(lambda r: r["approval"])
        card = row["approval"]
        assert card["tool"] == "feishu_send" and BODY in card["argsPreview"] and TO in card["argsPreview"]
        assert row["body"] == BODY and hashlib.sha256(BODY.encode()).hexdigest() in card["argsPreview"]
        if case == "changed-scope":
            config["app_id"] = "cli_other"
            config_file.write_text(json.dumps({"feishu": config}))
        response = await app.request("approval/respond", dict(turnId=row["wakeKey"],
            requestId=card["requestId"], version=card["version"], approved=allow, remember="once"))
        assert response["accepted"]

    app = await start()
    try:
        delivery = {"kind": "connector", "connector": "feishu", "recipient": TO} if case == "after-id" else {"kind": "feishu", "recipient": TO}
        await app.request("responsibility/register", dict(id="inventory", purpose="Scheduled inventory check",
            sources=[], cron="", expiresAt="2099-01-01T00:00:00Z", budget={"wallMs": 90000, "tools": 1},
            plan=dict(trigger=dict(kind="every", intervalSeconds=3600),
                      action=dict(kind="reminder", version=1, config=dict(text=BODY)), delivery=delivery)))
        await app.kill()
        due = int(time.time() * 1000)
        duplicate_tick()
        app = await start()
        await row_until(lambda r: r["approval"])
        duplicate_tick()
        await recovery.wait_for(lambda: query("SELECT next_due_ms>? FROM responsibilities", due) == [(1,)],
                                "duplicate trigger during approval")
        assert not remote.log and query("SELECT count(*) FROM responsibility_runs") == [(1,)]
        await answer(case != "denied")
        if case in ("before-post", "after-post", "after-id"):
            await recovery.wait_for(remote.hold.is_set, "HTTP interruption point")
            phase, started, mid = query("SELECT json_extract(checkpoint,'$.phase'),send_started,message_id FROM periodic_reminders")[0]
            assert phase == "Dispatched" and started == int(case != "before-post")
            assert mid == (MID if case == "after-id" else None)
            await app.kill()
            remote.release.set()
            duplicate_tick()
            app = await start()
            if case == "before-post":
                assert not remote.log
                await answer(True)
        expected = {"denied": "denied", "before-post": "confirmed", "after-id": "confirmed"}.get(case, "review")
        row = await row_until(lambda r: r["status"] in ("review", "confirmed", "denied", "draft"))
        assert row["status"] == expected, (case, row)
        paused = expected == "review" and case != "changed-scope"
        assert query("SELECT status FROM responsibilities") == [("paused" if paused else "active",)]
        if paused:
            assert "Verify Feishu delivery" in row["detail"]
            await app.request("responsibility/setPaused", {"id": "inventory", "paused": False})
        await app.kill()
        duplicate_tick()
        app = await start()
        await recovery.wait_for(lambda: query("SELECT next_due_ms>? FROM responsibilities", due) == [(1,)], "redelivered tick")
        assert (await row_until(lambda r: r["wakeKey"] == row["wakeKey"]))["status"] == expected
        assert query("SELECT count(*) FROM wake_inbox") == [(1,)]
        assert query("SELECT count(*) FROM periodic_reminders") == [(1,)]
        assert query("SELECT count(*) FROM responsibility_runs") == [(1,)]
        assert query("SELECT count(*) FROM model_requests") == [(0,)]
        posts = [r[2] for r in remote.log if r[0] == "POST"]
        gets = [r for r in remote.log if r[0] == "GET"]
        assert len(posts) == int(case not in ("denied", "changed-scope")) == row["toolsUsed"]
        assert all(p["receive_id"] == TO and json.loads(p["content"]) == {"text": BODY} for p in posts)
        if expected == "confirmed":
            assert MID in row["detail"] and query("SELECT status,ref FROM receipts") == [("confirmed", "feishu:" + MID)]
        else:
            assert query("SELECT count(*) FROM receipts WHERE status='confirmed'") == [(0,)]
        assert len(gets) == {"before-post": 1, "after-id": 2, "lost-readback": 1, "wrong-body": 1}.get(case, 0)
        print(f"PASS {case}: POST={len(posts)} GET={len(gets)} status={expected} paused={paused}", flush=True)
        if case == "before-post":
            await app.kill()
            due = int(time.time() * 1000)
            duplicate_tick()
            app = await start()
            await row_until(lambda r: r["wakeKey"] != row["wakeKey"] and r["approval"])
            assert len([r for r in remote.log if r[0] == "POST"]) == 1
            await answer(False)
            await row_until(lambda r: r["status"] == "denied")
            assert query("SELECT count(*) FROM responsibility_runs") == [(2,)]
            assert len([r for r in remote.log if r[0] == "POST"]) == 1
            print("PASS next due time asks independently; denial adds zero sends", flush=True)
    finally:
        remote.release.set()
        await app.kill()


async def main():
    for case in ("before-post", "after-post", "after-id", "lost-reply", "lost-readback", "wrong-body", "redirect-post", "denied", "changed-scope"):
        with tempfile.TemporaryDirectory(prefix="jeeves-periodic-feishu-") as tmp, Receiver(case) as remote:
            thread = threading.Thread(target=remote.serve_forever, daemon=True)
            thread.start()
            try:
                await exercise(Path(tmp), remote)
            finally:
                remote.release.set()
                remote.shutdown()
                thread.join()


if __name__ == "__main__":
    asyncio.run(main())
