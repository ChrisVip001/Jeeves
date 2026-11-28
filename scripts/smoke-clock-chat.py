#!/usr/bin/env python3
"""Kill the resident worker around the main-chat receiver's commit, then replay the clock."""
import asyncio
import importlib.util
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
                    action=dict(kind="reminder", version=1, config={"text": BODY}),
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
            await app.kill()
            app = None
            received = rows("SELECT id FROM insert_history")
            assert len(received) == int(after)
            db.executescript(
                "DROP TRIGGER hold_checkpoint; DROP TRIGGER hold_report; DROP TRIGGER IF EXISTS hold_inbox;"
            )
            if alteration == "paused":
                db.execute(
                    "UPDATE responsibilities SET status='paused', revision=revision+1"
                )
            elif alteration == "edited":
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
                ) == [("assistant", "jeeves-main", key, BODY)]
                assert f"chat:{attempts[0][0]}" in reports[0]["detail"]
            elif alteration == "edited":
                assert f"chat:{received[0][0]}" in reports[0]["detail"]
            assert rows("SELECT count(*) FROM wake_inbox") == [(1,)]
            assert rows("SELECT count(*) FROM model_requests") == [(0,)]
            print(
                f"PASS {trigger} after={after} alteration={alteration} receiver_inserts={len(attempts)} status={expected}",
                flush=True,
            )
    finally:
        if app is not None:
            await app.kill()


async def main():
    for trigger, after, alteration in [
        ("at", False, None),
        ("after", True, None),
        ("cron", True, "edited"),
        ("every", False, "paused"),
        ("every", True, "paused"),
    ]:
        with tempfile.TemporaryDirectory(prefix="jeeves-clock-chat-") as tmp:
            await exercise(Path(tmp), trigger, after, alteration)


if __name__ == "__main__":
    asyncio.run(main())
