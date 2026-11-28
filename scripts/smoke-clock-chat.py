#!/usr/bin/env python3
"""Kill the resident worker around the main-chat receiver's commit, then replay the clock."""
import asyncio
import importlib.util
import json
import sqlite3
import tempfile
import time
from contextlib import closing
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location(
    "recovery", ROOT / "scripts/smoke-recovery.py"
)
recovery = importlib.util.module_from_spec(spec)
spec.loader.exec_module(recovery)
BINARY = ROOT / "target/debug/jeeves"
BODY = "请确认交接时间。"
TRIGGERS = {
    "at": {"kind": "at", "at": "2098-12-30T00:00:00Z"},
    "after": {"kind": "after", "delaySeconds": 3600},
    "every": {"kind": "every", "intervalSeconds": 3600},
    "cron": {"kind": "cron", "expression": "0 8 * * *", "timeZone": "Asia/Shanghai"},
}


async def exercise(home, trigger, after, alteration=None):
    app = await recovery.App.start(BINARY, home, home)
    try:
        action = dict(kind="reminder", version=1, config={"text": BODY})
        if alteration == "source-changed":
            action = dict(
                kind="digest",
                version=1,
                config={
                    "sources": ["openTasks"],
                    "options": {
                        "timeZone": "UTC",
                        "calendarWindow": "today",
                        "layout": "list",
                    },
                },
            )
        await app.request(
            "responsibility/register",
            dict(
                id="clock",
                purpose="Main-chat reminder",
                sources=[],
                cron="",
                expiresAt="2099-01-01T00:00:00Z",
                budget={"wallMs": 90000},
                plan=dict(
                    trigger=TRIGGERS[trigger],
                    delivery={"kind": "chat"},
                    action=action,
                ),
            ),
        )
        await app.kill()
        app = None
        due = int(time.time() * 1000)
        with closing(sqlite3.connect(home / "state.db", isolation_level=None)) as db:

            def rows(sql, *args):
                return db.execute(sql, args).fetchall()

            def replay():
                db.execute(
                    "UPDATE responsibilities SET next_due_ms=? WHERE id='clock'", (due,)
                )

            db.executescript(
                """
                CREATE TABLE insert_history(id INTEGER);
                CREATE TRIGGER count_chat AFTER INSERT ON chat_log
                WHEN NEW.source LIKE 'responsibility:%' BEGIN
                    INSERT INTO insert_history VALUES(NEW.id); END;
                CREATE TRIGGER hold_checkpoint BEFORE UPDATE OF checkpoint ON periodic_runs
                WHEN json_extract(OLD.checkpoint,'$.phase')='Dispatched' BEGIN
                    SELECT RAISE(ABORT,'receiver checkpoint gate'); END;
                CREATE TRIGGER hold_report BEFORE UPDATE OF status ON responsibility_runs
                WHEN NEW.status='review' BEGIN SELECT RAISE(ABORT,'report gate'); END;
            """
            )
            if not after:
                db.execute(
                    """CREATE TRIGGER hold_inbox BEFORE INSERT ON chat_log
                    WHEN NEW.source LIKE 'responsibility:%' BEGIN SELECT RAISE(ABORT,'inbox gate'); END"""
                )
            if alteration == "source-changed":
                db.execute(
                    "INSERT INTO agent_tasks(id,title,status) VALUES('evidence','Review this source','pending')"
                )
            replay()
            app = await recovery.App.start(BINARY, home, home)
            await recovery.wait_for(
                lambda: rows(
                    """SELECT json_extract(checkpoint,'$.phase'),
                    chat_message_id IS NOT NULL FROM periodic_runs"""
                )
                == [("Dispatched", int(after))],
                "dispatch boundary",
            )
            if alteration == "paused":
                await app.request(
                    "responsibility/setPaused", {"id": "clock", "paused": True}
                )
                assert rows("SELECT state FROM wake_inbox") == [("reconcile",)]
            await app.kill()
            app = None
            received = rows("SELECT id FROM insert_history")
            assert len(received) == int(after)
            db.executescript(
                "DROP TRIGGER hold_checkpoint; DROP TRIGGER hold_report; DROP TRIGGER IF EXISTS hold_inbox;"
            )
            expected_body = BODY
            if alteration == "source-changed":
                [(expected_body,)] = rows("SELECT input FROM periodic_runs")
                assert "Review this source" in expected_body
                db.execute(
                    "UPDATE agent_tasks SET title='Different after restart' WHERE id='evidence'"
                )
            if alteration == "edited":
                db.execute(
                    "UPDATE chat_log SET content='changed' WHERE id=?", received[0]
                )
            replay()
            app = await recovery.App.start(BINARY, home, home)
            held = alteration == "edited" or (not after and alteration == "paused")
            expected = "review" if held else "confirmed"
            await recovery.wait_for(
                lambda: rows("SELECT status FROM responsibility_runs") == [(expected,)],
                "settled report",
            )
            await app.kill()
            app = None
            replay()
            app = await recovery.App.start(BINARY, home, home)
            if alteration != "paused":
                await recovery.wait_for(
                    lambda: rows(
                        "SELECT next_due_ms IS NULL OR next_due_ms>? FROM responsibilities",
                        due,
                    )
                    == [(1,)],
                    "duplicate clock replay",
                )
            reports = (await app.request("responsibility/reports", {"id": "clock"}))[
                "reports"
            ]
            assert len(reports) == 1 and reports[0]["status"] == expected
            attempts = rows("SELECT id FROM insert_history")
            assert len(attempts) == int(after or not held)
            if after:
                assert attempts == received
            if not held:
                key = reports[0]["wakeKey"]
                assert rows(
                    "SELECT role,session_id,source,content FROM chat_log WHERE id=?",
                    *attempts[0],
                ) == [("assistant", "jeeves-main", key, expected_body)]
                assert f"chat:{attempts[0][0]}" in reports[0]["detail"]
            elif alteration == "edited":
                assert f"chat:{received[0][0]}" in reports[0]["detail"]
            assert rows("SELECT state FROM wake_inbox") == [
                ("reconcile" if held else "delivered",)
            ]
            assert rows("SELECT count(*) FROM model_requests") == [(0,)]
            print(
                f"PASS {trigger} after={after} alteration={alteration} receiver_inserts={len(attempts)} status={expected}",
                flush=True,
            )
    finally:
        if app is not None:
            await app.kill()


def check_settlement_upgrade():
    migrations = sorted((ROOT / "runtime/crates/jeeves-state/migrations").glob("*.sql"))
    with closing(sqlite3.connect(":memory:")) as db:
        db.execute("PRAGMA foreign_keys=ON")
        for migration in migrations:
            if migration.name.startswith("0029_"):
                break
            db.executescript(migration.read_text())
        db.execute(
            """INSERT INTO responsibilities(id,purpose,sources_json,cron,expires_ms,budget_json,enabled_ms)
            VALUES('clock','reminder','[]','0 8 * * *',4102444800000,'{}',0)"""
        )
        receipt = {"id": "chat:9", "operation": "op", "digest": "approved-digest"}
        evidence = {
            "phase": {"Delivered": receipt},
            "operation": {"id": "op"},
            "reviews": [{"digest": "approved-digest", "allowed": True}],
        }
        for key, status, checkpoint in [
            ("received", "confirmed", json.dumps(evidence)),
            ("pending", "preparing", json.dumps(evidence)),
            ("unknown", "review", '{"phase":"Dispatched"}'),
            (
                "mismatch",
                "confirmed",
                json.dumps(dict(evidence, operation={"id": "other"})),
            ),
            ("broken", "confirmed", "unreadable checkpoint"),
        ]:
            db.execute(
                "INSERT INTO wake_inbox(source_key,target_task,state) VALUES(?,'responsibility:clock','reconcile')",
                (key,),
            )
            db.execute(
                "INSERT INTO responsibility_runs(wake_key,responsibility_id,status) VALUES(?,'clock',?)",
                (key, status),
            )
            db.execute(
                "INSERT INTO periodic_runs(wake_key,input,deadline_ms,checkpoint) VALUES(?,'body',4102444800000,?)",
                (key, checkpoint),
            )
        original = db.execute(
            "SELECT * FROM periodic_runs ORDER BY wake_key"
        ).fetchall()
        db.executescript(migration.read_text())
        assert db.execute(
            "SELECT source_key FROM wake_inbox WHERE state='delivered'"
        ).fetchall() == [("received",)]
        assert (
            db.execute("SELECT * FROM periodic_runs ORDER BY wake_key").fetchall()
            == original
        )
        assert not db.execute("PRAGMA foreign_key_check").fetchall()
        print(
            "PASS settlement upgrade reconciled 1 of 5 historical occurrences",
            flush=True,
        )


def check_clock_upgrade():
    migrations = sorted((ROOT / "runtime/crates/jeeves-state/migrations").glob("*.sql"))
    with closing(sqlite3.connect(":memory:")) as db:
        db.execute("PRAGMA foreign_keys=ON")
        for migration in migrations:
            if migration.name.startswith("0037_"):
                break
            db.executescript(migration.read_text())
        options = {"timeZone": "Asia/Tokyo"}
        sources = ["tasks"]
        db.executemany(
            """INSERT INTO responsibilities
            (id,purpose,sources_json,cron,expires_ms,budget_json,enabled_ms,status,digest_json)
            VALUES(?, '已核准的委托', ?, '0 8 * * *', 4102444800000, '{}', 0, ?, ?)""",
            [
                ("old", json.dumps(sources), "active", json.dumps(options)),
                ("declaration", "[]", "paused", None),
            ],
        )
        db.executemany(
            """INSERT INTO wake_inbox(source_key,target_task,state,responsibility_revision)
            VALUES(?, 'responsibility:old', ?, 1)""",
            [("responsibility:old:42", "pending"), ("held-event", "reconcile")],
        )
        history = db.execute("SELECT * FROM responsibility_revisions ORDER BY 1,2").fetchall()
        db.executescript(migration.read_text())
        plan, due = db.execute("SELECT plan_json,next_due_ms FROM responsibilities WHERE id='old'").fetchone()
        assert due == 0 and json.loads(plan) == {
            "trigger": {"kind": "cron", "expression": "0 8 * * *", "timeZone": "Asia/Tokyo"},
            "action": {"kind": "digest", "version": 1, "config": {"sources": sources, "options": options}},
            "delivery": {"kind": "chat"},
        }
        assert db.execute("SELECT plan_json,status FROM responsibilities WHERE id='declaration'").fetchone() == (None, "paused")
        assert db.execute("SELECT source_key,state,due_ms,responsibility_revision FROM wake_inbox ORDER BY 1").fetchall() == [
            ("held-event", "reconcile", None, 1),
            ("responsibility:old:42", "pending", 2520000, 1),
        ]
        assert db.execute("SELECT * FROM responsibility_revisions ORDER BY 1,2").fetchall() == history
        for table in ["responsibility_runs", "receipts"]:
            assert db.execute(f"SELECT count(*) FROM {table}").fetchone() == (0,)
        assert not db.execute("PRAGMA foreign_key_check").fetchall()
        print("PASS digest upgrade preserved approved inputs, historical wake IDs and revision evidence", flush=True)


async def main():
    check_settlement_upgrade()
    check_clock_upgrade()
    for trigger, after, alteration in [
        ("at", False, None),
        ("after", True, None),
        ("after", False, "source-changed"),
        ("cron", True, "edited"),
        ("every", False, "paused"),
        ("every", True, "paused"),
    ]:
        with tempfile.TemporaryDirectory(prefix="jeeves-clock-chat-") as tmp:
            await exercise(Path(tmp), trigger, after, alteration)


if __name__ == "__main__":
    asyncio.run(main())
