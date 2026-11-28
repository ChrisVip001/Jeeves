"""Crash a real cron worker at the lease, stored response and file acknowledgment boundaries."""

import argparse
import asyncio
from datetime import datetime, timedelta
import importlib.util
import json
from pathlib import Path
import sqlite3
import tempfile

spec = importlib.util.spec_from_file_location(
    "contracts", Path(__file__).with_name("smoke-runtime-contract.py")
)
contracts = importlib.util.module_from_spec(spec)
spec.loader.exec_module(contracts)
reply = "Signed inventory record. " * 90 + "End of full report."


class Model(contracts.Fixture):
    executions = 0

    def answer(self, message):
        if message.get("tools"):
            self.executions += 1
            return [contracts.text(reply)]
        return [contracts.text('{"retrieve":false}')]


async def exercise(home):
    model = Model(home, "cron", "openai")
    profile = dict(
        id="fixture",
        provider="ollama",
        model="fixture",
        small_model="fixture",
        base_url=f"http://127.0.0.1:{model.http.server_port}/v1",
        key_source="env:JEEVES_RECOVERY_TEST_KEY",
    )
    (home / "models.json").write_text(
        json.dumps(dict(active="fixture", profiles=[profile]))
    )

    async def boot():
        return await contracts.recovery.App.start(contracts.BINARY, home, home)

    app = None
    try:
        app = await boot()
        await app.kill()
        due = datetime.now().replace(second=0, microsecond=0) - timedelta(minutes=3)
        last = (due - timedelta(minutes=2)).strftime("%Y-%m-%dT%H:%M")
        cron = f"{due.minute} {due.hour} {due.day} {due.month} *"
        with sqlite3.connect(home / "state.db", isolation_level=None) as db:
            db.execute(
                "INSERT INTO schedule_jobs(name,cron,prompt) VALUES('probe',?,'Produce full report')",
                (cron,),
            )
            db.execute(
                "INSERT INTO schedule_state(name,last_fired_minute) VALUES('probe',?)",
                (last,),
            )
            db.executescript("""
                CREATE TRIGGER hold_cron AFTER INSERT ON trigger_executions BEGIN
                    UPDATE trigger_executions SET phase='leased',generation=1,lease_until=unixepoch()+3600 WHERE wake_key=NEW.wake_key; END;
                CREATE TRIGGER reject_handoff BEFORE INSERT ON schedule_completions
                    BEGIN SELECT RAISE(ABORT,'injected projection failure'); END;
                CREATE TRIGGER lose_file_ack BEFORE UPDATE OF output_written_at ON schedule_completions
                    WHEN NEW.output_written_at IS NOT NULL BEGIN SELECT RAISE(ABORT,'injected file receipt loss'); END;
            """)

            async def wait(sql, expected):
                await contracts.recovery.wait_for(
                    lambda: db.execute(sql).fetchall() == expected, sql, timeout=28
                )

            app = await boot()
            await wait(
                "SELECT phase,generation FROM trigger_executions", [("leased", 1)]
            )
            await app.kill()
            assert model.executions == 0
            db.execute("UPDATE trigger_executions SET lease_until=0")
            app = await boot()
            await wait(
                "SELECT phase,generation FROM trigger_executions", [("prepared", 2)]
            )
            assert model.executions == 1
            assert not db.execute("SELECT * FROM schedule_completions").fetchall()
            await app.kill()
            db.execute("DROP TRIGGER reject_handoff")
            app = await boot()
            folder = home / "outbox"
            await contracts.recovery.wait_for(
                lambda: bool(list(folder.glob("schedule-probe-*.md"))),
                "first file receipt",
            )
            (path,) = folder.glob("schedule-probe-*.md")
            identity = (path.stat().st_ino, path.stat().st_mtime_ns)
            assert reply in path.read_text()
            assert db.execute(
                "SELECT output_written_at FROM schedule_completions"
            ).fetchall() == [(None,)]
            await app.kill()
            db.execute("DROP TRIGGER lose_file_ack")
            app = await boot()
            await wait(
                "SELECT state FROM wake_inbox WHERE target_task='probe'",
                [("delivered",)],
            )
            await app.kill()
            db.execute(
                "UPDATE schedule_state SET last_fired_minute=? WHERE name='probe'",
                (last,),
            )
            app = await boot()
            await wait(
                "SELECT reason FROM schedule_skips WHERE name='probe'",
                [("Occurrence already admitted",)],
            )
            assert identity == (path.stat().st_ino, path.stat().st_mtime_ns)
            assert model.executions == 1
            assert db.execute("SELECT count(*) FROM task_runs").fetchone() == (1,)
            assert db.execute(
                "SELECT count(*) FROM schedule_completions"
            ).fetchone() == (1,)
            print(
                "PASS cron: expired first lease, one model execution, one Run, one unmodified outbox file across receipt loss and replay"
            )
    finally:
        if app:
            await app.kill()
        model.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    if args.output:
        args.output.mkdir(parents=True, exist_ok=False)
        asyncio.run(exercise(args.output))
    else:
        with tempfile.TemporaryDirectory() as temp:
            asyncio.run(exercise(Path(temp)))
