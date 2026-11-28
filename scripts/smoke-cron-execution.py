"""Crash a real cron worker at the lease, stored response and file acknowledgment boundaries."""

import argparse
import asyncio
from datetime import datetime, timedelta
import importlib.util
import json
import os
import subprocess
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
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
    hold_reply = False

    def answer(self, message):
        if message.get("tools"):
            self.executions += 1
            if self.hold_reply:
                self.release.wait(20)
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

    received = []
    release = threading.Event()

    class Receiver(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_POST(self):
            received.append(json.loads(self.rfile.read(int(self.headers["Content-Length"]))))
            release.wait(12)

    receiver = ThreadingHTTPServer(("127.0.0.1", 0), Receiver)
    threading.Thread(target=receiver.serve_forever, daemon=True).start()
    (home / "notify.json").write_text(json.dumps({"slack": f"http://127.0.0.1:{receiver.server_port}"}))

    async def boot():
        return await contracts.recovery.App.start(contracts.BINARY, home, home, extra_env={"JEEVES_NOTIFY": "1"})

    app = None
    try:
        app = await boot()
        await app.kill()
        due = datetime.now().replace(second=0, microsecond=0) - timedelta(minutes=3)
        last = (due - timedelta(minutes=2)).strftime("%Y-%m-%dT%H:%M")
        cron = f"{due.minute} {due.hour} {due.day} {due.month} *"
        with sqlite3.connect(home / "state.db", isolation_level=None) as db:
            db.execute(
                "INSERT INTO schedule_jobs(name,cron,prompt,delivery) VALUES('probe',?,'Produce full report','notify')",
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
            assert not received
            db.execute("DROP TRIGGER lose_file_ack")
            app = await boot()
            await wait(
                "SELECT state FROM wake_inbox WHERE target_task='probe'",
                [("delivered",)],
            )
            await contracts.recovery.wait_for(lambda: len(received) == 1, "receiver accepted the cron notice")
            await app.kill()
            release.set()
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
            assert db.execute("SELECT status FROM task_completions WHERE task_id LIKE 'schedule:probe:%'").fetchall() == [("produced_unverified",)]
            history = json.loads(subprocess.check_output(
                [contracts.BINARY, "schedule", "history", "probe"], env=dict(os.environ, JEEVES_HOME=str(home))
            ))
            assert any(r["status"] == "skipped" and r["detail"] == "Occurrence already admitted" for r in history), history
            assert any(r["kind"] == "cron notification" and r["status"] == "review" for r in history), history
            assert len(received) == 1 and "probe" in received[0]["text"], received
            print(
                "PASS cron: expired first lease, one model execution, one Run, one unmodified outbox file and one HTTP receipt despite lost acknowledgment and replay"
            )
            await app.kill()
            db.execute("DROP TRIGGER hold_cron")
            db.execute("INSERT INTO schedule_jobs(name,cron,prompt,delivery) VALUES('inflight',?,'Check stock','quiet')", (cron,))
            db.execute("INSERT INTO schedule_state(name,last_fired_minute) VALUES('inflight',?)", (last,))
            model.hold_reply = True
            app = await boot()
            await contracts.recovery.wait_for(lambda: model.executions == 2, "in-flight model request")
            await app.kill()
            model.release.set()
            db.execute("UPDATE trigger_executions SET lease_until=0 WHERE phase='executing'")
            for _ in range(2):
                app = await boot()
                await wait("SELECT status FROM schedule_completions WHERE name='inflight'", [("needs_attention",)])
                await app.kill()
            assert model.executions == 2 and len(received) == 1
            assert db.execute("SELECT status,notify_requested FROM task_completions WHERE task_id LIKE 'schedule:inflight:%'").fetchall() == [("needs_attention", 0)]
            print("PASS in-flight cron: one observed model execution, no completion delivery, held for review after two restarts")
    finally:
        if app:
            await app.kill()
        release.set()
        receiver.shutdown()
        receiver.server_close()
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
