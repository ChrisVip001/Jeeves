#!/usr/bin/env python3
"""Run the registered research duty against independent model and Feishu HTTP receivers."""

import argparse
import asyncio
from contextlib import closing, ExitStack
from datetime import datetime, timedelta, timezone
import hashlib
import http.client
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import importlib.util
import json
import os
from pathlib import Path
import sqlite3
import tempfile
import threading

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location(
    "recovery", ROOT / "scripts/smoke-recovery.py"
)
recovery = importlib.util.module_from_spec(spec)
spec.loader.exec_module(recovery)
URL = "https://evidence.example.test/weekly"
QUOTE = "Atlas completed 12 reviews. Two findings still await independent verification."
CASES = {
    "restart": "confirmed",
    "lost-post": "review",
    "model-lost": "review",
    "denied": "denied",
    "wrong-id": "review",
    "missing": "review",
    "mismatch": "review",
    "budget": "review",
    "paused": "review",
    "crash": "review",
    "draft": "draft",
}


def evidence(path, mode):
    path.mkdir()
    sources = path / "sources"
    sources.mkdir()
    digest = hashlib.sha256(QUOTE.encode()).hexdigest()
    relative = f"sources/{digest[:16]}.txt"
    (path / relative).write_text(QUOTE)
    record = dict(
        url=URL,
        path=relative,
        sha256=digest,
        fetchedAt=(datetime.now(timezone.utc) - timedelta(days=1)).isoformat(),
    )
    (sources / "index.jsonl").write_text(json.dumps(record))
    quote = "Atlas completed 99 reviews." if mode == "mismatch" else QUOTE
    if mode != "missing":
        (path / "claims.json").write_text(
            json.dumps(
                [dict(claimId="result", text=quote, quote=quote, sourceRefs=[URL])]
            )
        )


class Endpoint(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def packet(self):
        return json.loads(self.rfile.read(int(self.headers["Content-Length"])))

    def reply(self, packet, status=200):
        data = json.dumps(packet).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        try:
            self.wfile.write(data)
        except ConnectionError:
            pass


class Feishu(Endpoint):
    def do_POST(self):
        packet = self.packet()
        if self.path.endswith("/internal"):
            self.reply(dict(code=0, tenant_access_token="fixture"))
            return
        self.server.posts.append(packet)
        assert self.headers["Authorization"] == "Bearer fixture"
        assert self.path == "/open-apis/im/v1/messages?receive_id_type=chat_id"
        if self.server.case == "crash":
            self.server.received.set()
            self.server.release.wait(30)
        elif self.server.case != "lost-post":
            self.reply(dict(code=0, data=dict(message_id="om_received")))

    def do_GET(self):
        self.server.reads.append(self.path)
        assert self.path == "/open-apis/im/v1/messages/om_received"
        packet = self.server.posts[0]
        mid = "om_other" if self.server.case == "wrong-id" else "om_received"
        self.reply(
            dict(
                code=0,
                data=dict(
                    items=[
                        dict(
                            message_id=mid,
                            chat_id=packet["receive_id"],
                            msg_type=packet["msg_type"],
                            body=dict(content=packet["content"]),
                        )
                    ]
                ),
            )
        )


class Author(Endpoint):
    def do_POST(self):
        packet = self.packet()
        self.server.calls.append(packet)
        assert len(self.server.calls) == 1, "duplicate generation"
        assert (
            QUOTE in packet["messages"][-1]["content"]
            and URL in packet["messages"][-1]["content"]
        )
        assert not packet.get("tools") and self.path.endswith("/chat/completions")
        if self.server.case == "model-lost":
            self.server.received.set()
            self.server.release.wait(30)
            return
        if self.server.key:
            remote = http.client.HTTPSConnection("api.deepseek.com", timeout=90)
            try:
                remote.request(
                    "POST",
                    "/chat/completions",
                    body=json.dumps(packet).encode(),
                    headers={
                        "Authorization": "Bearer " + self.server.key,
                        "Content-Type": "application/json",
                    },
                )
                response = remote.getresponse()
                result = json.loads(response.read())
                self.server.upstream.append((response.status, result.get("id")))
                if response.status != 200:
                    self.reply({"error": "upstream request failed"}, response.status)
                    return
            finally:
                remote.close()
        else:
            result = dict(
                choices=[
                    dict(
                        finish_reason="stop",
                        message=dict(
                            role="assistant",
                            content="研究周报：Atlas 本期完成 12 项审查，其中两项发现仍待独立核实。",
                        ),
                    )
                ],
                usage=dict(prompt_tokens=85, completion_tokens=24),
            )
        self.server.drafts.append(result["choices"][0]["message"]["content"].strip())
        self.reply(result)


def endpoint(stack, handler, case):
    service = stack.enter_context(ThreadingHTTPServer(("127.0.0.1", 0), handler))
    service.case = case
    service.release, service.received = threading.Event(), threading.Event()
    thread = threading.Thread(target=service.serve_forever, daemon=True)
    thread.start()
    stack.callback(service.shutdown)
    stack.callback(service.release.set)
    return service


async def exercise(home, name, key):
    with ExitStack() as stack:
        model = endpoint(stack, Author, name)
        model.key, model.calls, model.drafts, model.upstream = key, [], [], []
        feishu = endpoint(stack, Feishu, name)
        feishu.posts, feishu.reads = [], []
        config = dict(
            app_id="cli_fixture",
            app_secret="env:JEEVES_RECOVERY_TEST_KEY",
            base_url=f"http://127.0.0.1:{feishu.server_port}",
            receive_id_type="chat_id",
            live=name != "draft",
            allow_recipients=["oc_weekly"],
        )
        (home / "connectors.json").write_text(json.dumps({"feishu": config}))
        profile = dict(
            id="writer",
            provider="deepseek",
            model="deepseek-flash",
            small_model="deepseek-flash",
            key_source="env:JEEVES_RECOVERY_TEST_KEY",
            base_url=f"http://127.0.0.1:{model.server_port}",
        )
        (home / "models.json").write_text(
            json.dumps(dict(active="writer", profiles=[profile]))
        )
        root = home / "study"
        evidence(root, name)

        async def start():
            return await recovery.App.start(
                ROOT / "target/debug/jeeves",
                home,
                home,
                approval="on-request",
                extra_env={"JEEVES_LLM_TIMEOUT": "100"},
            )

        def db(sql, *args):
            with closing(sqlite3.connect(home / "state.db")) as con:
                return con.execute(sql, args).fetchall()

        def replay(due):
            with closing(sqlite3.connect(home / "state.db")) as con:
                con.execute(
                    "UPDATE responsibilities SET enabled_ms=?,next_due_ms=? WHERE id='weekly'",
                    (due, due),
                )
                con.commit()

        app = await start()

        async def report_until(test):
            async def poll():
                while True:
                    rows = (
                        await app.request("responsibility/reports", {"id": "weekly"})
                    )["reports"]
                    if rows:
                        assert len(rows) == 1, rows
                        if test(rows[0]):
                            return rows[0]
                        assert rows[0]["status"] not in (
                            "draft",
                            "denied",
                            "review",
                            "confirmed",
                        ), rows[0]
                    await asyncio.sleep(0.05)

            return await asyncio.wait_for(poll(), 110 if key else 20)

        try:
            task = await app.request("task/create", dict(title="Atlas", cwd=str(root)))
            await app.request(
                "responsibility/register",
                dict(
                    id="weekly",
                    purpose="用中文写一份 Atlas 研究周报，区分已完成的审查和仍待核实的发现。",
                    sources=[URL],
                    cron="0 9 * * 1",
                    expiresAt="2099-01-01T00:00:00Z",
                    budget=dict(tools=1 if name in ("budget", "draft") else 2),
                    weeklyReport=dict(taskId=task["task"]["id"], recipient="oc_weekly"),
                ),
            )
            await app.kill()
            due = int(datetime.now(timezone.utc).timestamp()) // 60 * 60_000
            replay(due)
            app = await start()
            if name == "model-lost":
                await recovery.wait_for(model.received.is_set, "generation in flight")
                assert db(
                    "SELECT json_extract(checkpoint,'$.phase') FROM periodic_runs"
                ) == [("ModelPending",)]
                await app.kill()
                model.release.set()
                replay(due)
                app = await start()
            if name not in ("model-lost", "budget", "draft", "missing", "mismatch"):
                row = await report_until(lambda r: r["approval"])
                original = row["body"]
                if name == "restart":
                    assert not feishu.posts and len(model.calls) == 1
                    await app.kill()
                    (root / "claims.json").unlink()
                    replay(due)
                    app = await start()
                    row = await report_until(lambda r: r["approval"])
                    assert row["body"] == original and len(model.calls) == 1
                card = row["approval"]
                assert (
                    original in card["argsPreview"]
                    and "chat_id:oc_weekly" in card["argsPreview"]
                )
                assert (
                    hashlib.sha256(original.encode()).hexdigest() in card["argsPreview"]
                )
                if name == "paused":
                    await app.request(
                        "responsibility/setPaused", dict(id="weekly", paused=True)
                    )
                answer = await app.request(
                    "approval/respond",
                    dict(
                        turnId=row["wakeKey"],
                        requestId=card["requestId"],
                        approved=name != "denied",
                        remember="once",
                        version=card["version"],
                    ),
                )
                assert answer["accepted"]
                if name == "crash":
                    await recovery.wait_for(feishu.received.is_set, "remote accepted")
                    await app.kill()
                    feishu.release.set()
                    replay(due)
                    app = await start()
            row = await report_until(lambda r: r["status"] == CASES[name])
            if name in ("model-lost", "lost-post", "crash", "wrong-id"):
                assert db("SELECT status FROM responsibilities") == [("paused",)]
                await app.request(
                    "responsibility/setPaused", dict(id="weekly", paused=False)
                )
            await app.kill()
            replay(due)
            app = await start()
            if name != "paused":
                await recovery.wait_for(
                    lambda: (
                        db("SELECT next_due_ms>? FROM responsibilities", due) == [(1,)]
                    ),
                    "repeat tick",
                )
            assert (
                db("SELECT count(*) FROM wake_inbox")
                == db("SELECT count(*) FROM periodic_runs")
                == [(1,)]
            )
            assert db("SELECT count(*) FROM responsibility_runs") == [(1,)]
            if name == "wrong-id":
                assert db("SELECT status FROM receipts") == [("failed",)]
            if name == "restart":
                assert (
                    db(
                        "SELECT count(*) FROM action_grants WHERE revoked_version>0 AND content_hash IS NOT NULL"
                    )[0][0]
                    >= 1
                )
            expected_calls = int(name not in ("missing", "mismatch"))
            assert len(model.calls) == expected_calls
            assert db(
                "SELECT count(*) FROM model_requests WHERE purpose='responsibility'"
            ) == [(expected_calls,)]
            posted = len(feishu.posts)
            assert posted == int(name in ("restart", "lost-post", "crash", "wrong-id"))
            assert row["toolsUsed"] == 1 + posted
            if model.drafts:
                draft = model.drafts[0]
                assert (
                    "Atlas" in draft
                    and "12" in draft
                    and (
                        ("两" in draft or "二" in draft or "2" in draft)
                        and ("核" in draft or "验" in draft)
                    )
                ), draft
                assert (
                    row["body"].startswith(draft)
                    and QUOTE in row["body"]
                    and URL in row["body"]
                )
            else:
                assert row["body"] is None
            for post in feishu.posts:
                assert (
                    post["receive_id"] == "oc_weekly"
                    and json.loads(post["content"])["text"] == row["body"]
                )
            if row["status"] == "confirmed":
                assert db("SELECT ref,status FROM receipts") == [
                    ("feishu:om_received", "confirmed")
                ]
            else:
                assert not db("SELECT id FROM receipts WHERE status='confirmed'")
            result = dict(
                case=name,
                modelRequests=len(model.calls),
                posts=posted,
                reads=len(feishu.reads),
                status=row["status"],
                upstream=model.upstream,
            )
            if key:
                assert (
                    len(model.upstream) == 1
                    and model.upstream[0][0] == 200
                    and model.upstream[0][1]
                )
                result.update(
                    model="deepseek-flash",
                    draft=model.drafts[0],
                    report=row["body"],
                    tokens=db("SELECT input_tokens,output_tokens FROM model_requests")[
                        0
                    ],
                )
            print(json.dumps(result, ensure_ascii=False), flush=True)
        finally:
            model.release.set()
            feishu.release.set()
            await app.kill()


def check_upgrade():
    migrations = sorted((ROOT / "runtime/crates/jeeves-state/migrations").glob("*.sql"))
    with closing(sqlite3.connect(":memory:")) as db:
        db.execute("PRAGMA foreign_keys=ON")
        for migration in migrations:
            if migration.name.startswith("0027_"):
                break
            db.executescript(migration.read_text())
        db.execute("""INSERT INTO responsibilities(id,purpose,sources_json,cron,expires_ms,budget_json,enabled_ms)
            VALUES('r','Existing duty','[]','0 9 * * 1',4102444800000,'{}',0)""")
        db.execute(
            "INSERT INTO wake_inbox(source_key,target_task,responsibility_revision) VALUES('w','responsibility:r',1)"
        )
        db.execute(
            "INSERT INTO responsibility_runs(wake_key,responsibility_id,status) VALUES('w','r','preparing')"
        )
        db.execute("""INSERT INTO periodic_reminders(wake_key,text,deadline_ms,revision,checkpoint,recipient,send_started,message_id)
            VALUES('w','Original text',4102444800000,7,'{"phase":"Dispatched"}','oc_original',1,'om_original')""")
        original = db.execute("SELECT * FROM periodic_reminders").fetchone()
        db.executescript(migration.read_text())
        assert db.execute("SELECT * FROM periodic_runs").fetchone() == (
            *original,
            "reminder",
        )
        chat_migration = next(path for path in migrations if path.name.startswith("0028_"))
        db.executescript(chat_migration.read_text())
        assert db.execute("SELECT * FROM periodic_runs").fetchone() == (
            *original, "reminder", "feishu", None,
        )
        assert not db.execute("PRAGMA foreign_key_check").fetchall()


async def main():
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--live",
        action="store_true",
        help="use the official DeepSeek API via DEEPSEEK_API_KEY",
    )
    args = parser.parse_args()
    check_upgrade()
    key = os.environ.pop("DEEPSEEK_API_KEY") if args.live else None
    for name in ("restart", "lost-post") if args.live else CASES:
        with tempfile.TemporaryDirectory(prefix="jeeves-weekly-") as tmp:
            await exercise(Path(tmp), name, key)


if __name__ == "__main__":
    asyncio.run(main())
