#!/usr/bin/env python3
"""Restart the actual resident worker on either side of a recurring private receipt."""

import asyncio
import importlib.util
import json
import os
import sqlite3
import subprocess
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
BODY = "核对本期交接清单。"


async def exercise(home, after, pause=False):
    def dbquery(path, sql, *args):
        with closing(sqlite3.connect(home / path)) as con:
            return con.execute(sql, args).fetchall()

    source = home / "seed.txt"
    source.write_text("receiver fixture")
    subprocess.run(
        [BINARY, "engine", "start", "seed", "copy", source, "unused"],
        env={**os.environ, "JEEVES_HOME": str(home)},
        check=True,
        stdout=subprocess.DEVNULL,
    )
    receiver = home / "engine/inbox.sqlite"
    app = await recovery.App.start(BINARY, home, home)
    try:
        await app.request(
            "responsibility/register",
            dict(
                id="monthly",
                purpose="Private inventory reminder",
                sources=[],
                cron="",
                expiresAt="2099-01-01T00:00:00Z",
                budget={"wallMs": 90000},
                plan=dict(
                    trigger=dict(kind="every", intervalSeconds=3600),
                    action=dict(kind="reminder", version=1, config=dict(text=BODY)),
                    delivery=dict(kind="draft"),
                ),
            ),
        )
        await app.kill()
        app = None
        due = int(time.time() * 1000)

        def repeat_slot():
            with sqlite3.connect(home / "state.db") as con:
                con.execute(
                    "UPDATE responsibilities SET next_due_ms=? WHERE id='monthly'",
                    (due,),
                )

        repeat_slot()
        with (
            closing(sqlite3.connect(receiver)) as inbox,
            closing(sqlite3.connect(home / "state.db")) as journal,
        ):
            inbox.executescript(
                "CREATE TABLE attempts(id TEXT); CREATE TRIGGER count_insert BEFORE INSERT ON documents BEGIN INSERT INTO attempts VALUES(new.operation); END;"
            )
            inbox.execute("BEGIN IMMEDIATE")
            app = await recovery.App.start(BINARY, home, home)
            phase = lambda: (
                dbquery(
                    "state.db",
                    "SELECT json_extract(checkpoint,'$.phase') FROM periodic_reminders",
                )
                == [("Dispatched",)]
            )
            await recovery.wait_for(phase, "Engine dispatch intent")
            if after:
                journal.execute("BEGIN IMMEDIATE")
                inbox.rollback()
                await recovery.wait_for(
                    lambda: (
                        dbquery(receiver, "SELECT count(*) FROM documents") == [(1,)]
                    ),
                    "receiver commit",
                )
            previous = dbquery(receiver, "SELECT receipt FROM documents")
            assert len(previous) == int(after)
            await app.kill()
            app = None
            journal.rollback()
            inbox.rollback()
        repeat_slot()
        if pause:
            with sqlite3.connect(home / "state.db") as con:
                con.execute(
                    "UPDATE responsibilities SET revision=revision+1,status='paused' WHERE id='monthly'"
                )
        app = await recovery.App.start(BINARY, home, home)
        expected = "review" if pause and not after else "draft"
        await recovery.wait_for(
            lambda: (
                dbquery("state.db", "SELECT status FROM responsibility_runs")
                == [(expected,)]
            ),
            "settled occurrence",
        )
        await app.kill()
        app = None
        repeat_slot()
        app = await recovery.App.start(BINARY, home, home)
        if not pause:
            await recovery.wait_for(
                lambda: (
                    dbquery(
                        "state.db", "SELECT next_due_ms>? FROM responsibilities", due
                    )
                    == [(1,)]
                ),
                "duplicate clock replay",
            )
        rows = (await app.request("responsibility/reports", {"id": "monthly"}))[
            "reports"
        ]
        receipts = dbquery(receiver, "SELECT receipt FROM documents")
        count = 0 if expected == "review" else 1
        assert len(rows) == 1 and rows[0]["status"] == expected
        if count:
            assert rows[0]["body"] == BODY and receipts[0][0] in rows[0]["detail"]
            assert dbquery(receiver, "SELECT body FROM documents") == [(BODY,)]
        if after:
            assert receipts == previous
        assert len(receipts) == count and dbquery(
            receiver, "SELECT COUNT(*) FROM attempts"
        ) == [(count,)]
        assert dbquery("state.db", "SELECT COUNT(*) FROM wake_inbox") == [(1,)]
        assert dbquery("state.db", "SELECT COUNT(*) FROM model_requests") == [(0,)]
        assert dbquery(
            "state.db", "SELECT COUNT(*) FROM chat_log WHERE content=?", (BODY)
        ) == [(0,)]
        print(
            f"PASS after={after} pause={pause} atKill={len(previous)} deliveries={count} receipts={receipts}",
            flush=True,
        )
        if not pause:
            await app.kill()
            app = None
            due = int(time.time() * 1000)
            repeat_slot()
            app = await recovery.App.start(BINARY, home, home)
            await recovery.wait_for(
                lambda: (
                    dbquery(
                        "state.db",
                        "SELECT count(*) FROM responsibility_runs WHERE status='draft'",
                    )
                    == [(2,)]
                ),
                "next distinct due slot",
            )
            assert dbquery(
                receiver,
                "SELECT count(DISTINCT operation), count(DISTINCT receipt) FROM documents",
            ) == [(2, 2)]
            assert dbquery(receiver, "SELECT COUNT(*) FROM attempts") == [(2,)]
            assert dbquery("state.db", "SELECT COUNT(*) FROM model_requests") == [(0,)]
            print(
                "PASS next distinct due slot receives a separate reminder", flush=True
            )
    finally:
        if app is not None:
            await app.kill()


async def main():
    for after in (False, True):
        for pause in (False, True):
            with tempfile.TemporaryDirectory(prefix="jeeves-periodic-") as tmp:
                await exercise(Path(tmp), after, pause)


if __name__ == "__main__":
    asyncio.run(main())
