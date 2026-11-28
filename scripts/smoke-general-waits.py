"""Exercise pause, duplicate input, interrupted wake transactions and distinct run receipts."""

import argparse
import asyncio
import importlib.util
import json
from pathlib import Path
import sqlite3
import tempfile

spec = importlib.util.spec_from_file_location(
    "general", Path(__file__).with_name("smoke-general-react.py")
)
general = importlib.util.module_from_spec(spec)
spec.loader.exec_module(general)
condition = dict(
    source="reviewer", eventKey="inventory", description="Wait for the signed count"
)
payload = {"approvedCount": 37}
event = "audit-count-001"
request = "Prepare a private inventory draft, wait for the count, then report the reviewed result."


class Model(general.contracts.Fixture):
    def answer(self, message):
        if not message.get("tools"):
            return [general.contracts.text('{"retrieve":false}')]
        if self.case.startswith("active-") and not self.release.is_set():
            self.pause()
            return [general.contracts.use("late-tool", "read_file", path="late.txt")]
        observed = event in json.dumps(message["messages"])
        return [
            general.contracts.text(
                "Inventory confirmed: 37"
                if observed
                else "Inventory draft awaiting count"
            )
        ]


async def exercise(root, host):
    home = root / host
    home.mkdir()
    local = host == "standalone"
    db = home / ("engine/general/state.db" if local else "state.db")
    model = Model(root, host, "openai")
    profile = dict(
        id="fixture",
        provider="ollama",
        model="fixture",
        small_model="fixture",
        base_url=f"http://127.0.0.1:{model.http.server_port}",
        key_source="env:JEEVES_RECOVERY_TEST_KEY",
    )
    (home / "models.json").write_text(
        json.dumps(dict(active="fixture", profiles=[profile]))
    )
    env = dict(JEEVES_RECOVERY_TEST_KEY="fixture", JEEVES_LLM_RETRIES="0")
    key = "inventory"
    app = None

    def rows(sql):
        with sqlite3.connect(db, timeout=4) as conn:
            return conn.execute(sql).fetchall()

    async def cmd(name, *args):
        return await general.result(await general.engine(home, env, name, key, *args))

    async def boot():
        return await general.recovery.App.start(
            general.contracts.BINARY, home, root, extra_env=env
        )

    async def signal(data=payload):
        if local:
            await cmd(
                "signal",
                condition["source"],
                condition["eventKey"],
                event,
                json.dumps(data),
            )
        else:
            await app.request(
                "task/signal",
                dict(
                    conditionId=key + ":input",
                    source=condition["source"],
                    eventKey=condition["eventKey"],
                    eventId=event,
                    data=data,
                ),
            )

    async def wait(sql, expected):
        await general.recovery.wait_for(lambda: rows(sql) == expected, sql, timeout=20)

    status = "SELECT status FROM agent_tasks"
    terminal = "SELECT run_id,summary FROM task_completions WHERE status IN ('done','produced_unverified') ORDER BY rowid"
    try:
        if local:
            await cmd(
                "start", "fixture", request, "--wait-input", json.dumps(condition)
            )
            await cmd("drive")
        else:
            app = await boot()
            key = (
                await app.request(
                    "task/create",
                    dict(sessionId="jeeves-main", title=request, cwd=str(root)),
                )
            )["task"]["id"]
            await app.request("task/wait", dict(taskId=key, **condition))
            await app.request("task/start", dict(taskId=key, message=request))
        await wait("SELECT state FROM task_input_waits", [("waiting",)])
        rows("CREATE TABLE wake_probe(run_id TEXT NOT NULL)")
        rows(
            "CREATE TRIGGER count_claim AFTER UPDATE OF state ON task_input_waits WHEN OLD.state='waiting' AND NEW.state='claimed' BEGIN INSERT INTO wake_probe VALUES(NEW.run_id); END"
        )
        [(run,)] = rows("SELECT id FROM task_runs")
        if local:
            await cmd("pause")
        else:
            await app.request("task/suspend", dict(taskId=key))
        before = model.request_count
        if local:
            await cmd("resume")
            await cmd("drive")
            await cmd("pause")
        else:
            await app.request("task/resume", dict(taskId=key))
            await asyncio.sleep(1.2)
            await app.request("task/suspend", dict(taskId=key))
        assert model.request_count == before and not rows(
            "SELECT run_id FROM wake_probe"
        )
        if local:
            await asyncio.gather(signal(), signal())
        else:
            routed = await app.request(
                "task/wake",
                dict(
                    source=condition["source"],
                    eventKey=condition["eventKey"],
                    sourceKey=event,
                    data=payload,
                ),
            )
            assert routed["woken"] and routed["taskId"] == key, routed
            duplicate = await app.request(
                "task/wake",
                dict(
                    source=condition["source"],
                    eventKey=condition["eventKey"],
                    sourceKey=event,
                    data=payload,
                ),
            )
            assert duplicate["duplicate"] and not duplicate["woken"], duplicate
        await signal()
        try:
            await signal({"approvedCount": 99})
        except (AssertionError, RuntimeError) as error:
            assert "different data" in str(error), error
        else:
            raise AssertionError("conflicting event data was accepted")
        if local:
            for _ in range(2):
                await cmd("drive")
        else:
            await app.kill()
            app = await boot()
            await asyncio.sleep(1.4)
        assert rows(terminal) == [] and model.request_count == before
        assert rows("SELECT count(*) FROM task_input_events") == [(1,)]
        assert rows("SELECT consumed_run_id FROM task_input_conditions") == [(None,)]

        rows(
            "CREATE TRIGGER reject_claim BEFORE UPDATE OF status ON turn_checkpoints WHEN OLD.status='waiting_input' AND NEW.status='open' BEGIN SELECT RAISE(ABORT,'injected wake rollback'); END"
        )
        if local:
            proc = await general.engine(home, env, "resume", key)
            _, err = await proc.communicate()
            assert proc.returncode and b"injected wake rollback" in err, err
        else:
            await app.request("task/resume", dict(taskId=key))
            await general.recovery.wait_for(
                lambda: (
                    b"injected wake rollback" in (home / "process.log").read_bytes()
                ),
                "failed wake write",
            )
            await app.kill()
            app = None
        assert rows("SELECT state FROM task_input_waits") == [("waiting",)]
        assert rows("SELECT consumed_run_id FROM task_input_conditions") == [(None,)]
        assert model.request_count == before and not rows(terminal)
        assert not rows("SELECT run_id FROM wake_probe")
        rows("DROP TRIGGER reject_claim")
        if local:
            await cmd("drive")
        else:
            app = await boot()
        await wait(status, [("done",)])
        first = rows(terminal)
        assert first == [(run, "Inventory confirmed: 37")], first
        assert rows("SELECT consumed_run_id FROM task_input_conditions") == [(run,)]
        assert rows("SELECT count(*) FROM task_runs") == [(1,)]
        settled = model.request_count
        await signal()
        if local:
            await cmd("drive")
            await cmd("rerun", "follow-up-1")
            await cmd("rerun", "follow-up-1")
            await cmd("drive")
        else:
            await app.kill()
            app = await boot()
            await asyncio.sleep(1.2)
            assert model.request_count == settled
            follow = dict(
                sessionId="jeeves-main",
                taskId=key,
                messageId="follow-up-1",
                message="Report the confirmed count again",
            )
            await app.request("interaction/start", follow)
        await wait("SELECT count(*) FROM task_runs WHERE status='completed'", [(2,)])
        both = rows(terminal)
        assert len(both) == 2 and both[0] == first[0] and both[1][0] != run, both
        assert both[1][1] == "Inventory confirmed: 37", both
        assert rows("SELECT run_id FROM wake_probe") == [(run,)]
        assert rows("SELECT count(*) FROM agent_tasks") == [(1,)]
        final = model.request_count
        if local:
            await cmd("rerun", "follow-up-1")
            await cmd("drive")
        else:
            await app.kill()
            app = await boot()
            await app.request("interaction/start", follow)
            await asyncio.sleep(1.2)
        assert rows(terminal) == both and model.request_count == final
        assert rows("SELECT run_id FROM wake_probe") == [(run,)]
        print(
            f"PASS {host}: paused and rolled-back wake=0 requests, one event, original Run resumed; two Runs, two terminal receipts"
        )
    finally:
        if app:
            await app.kill()
        model.close()


async def pause_active(root):
    home = root / "active-standalone"
    home.mkdir()
    model = Model(home, "active-standalone", "openai")
    profile = dict(
        id="fixture",
        provider="ollama",
        model="fixture",
        small_model="fixture",
        base_url=f"http://127.0.0.1:{model.http.server_port}",
        key_source="env:JEEVES_RECOVERY_TEST_KEY",
    )
    (home / "models.json").write_text(
        json.dumps(dict(active="fixture", profiles=[profile]))
    )
    env = dict(JEEVES_RECOVERY_TEST_KEY="fixture", JEEVES_LLM_RETRIES="0")

    async def cmd(name, *args):
        return await general.result(
            await general.engine(home, env, name, "active", *args)
        )

    proc = None
    try:
        await cmd("start", "fixture", "Read late.txt and report the result.")
        proc = await general.engine(home, env, "drive", "active")
        await general.recovery.wait_for(
            lambda: (home / "pause").exists(), "held model response"
        )
        count = model.request_count
        paused = await cmd("pause")
        assert paused["status"] == "suspended", paused
        await general.result(proc)
        model.release.set()
        for _ in range(2):
            stopped = await cmd("drive")
            assert stopped["status"] == "suspended" and not stopped["operations"], (
                stopped
            )
        with sqlite3.connect(home / "engine/general/state.db") as conn:
            assert conn.execute("SELECT status FROM turn_checkpoints").fetchall() == [
                ("suspended",)
            ]
            assert conn.execute(
                "SELECT count(*) FROM task_completions WHERE status IN ('done','produced_unverified')"
            ).fetchone() == (0,)
        assert count == model.request_count
        print(
            "PASS standalone: paused an in-flight model request, zero subsequent tool dispatches or terminal receipts across two restarts"
        )
    finally:
        model.release.set()
        if proc and proc.returncode is None:
            await general.kill(proc)
        model.close()


async def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        output = args.output or Path(tmp)
        output.mkdir(parents=True, exist_ok=True)
        for host in ("standalone", "workbench"):
            await exercise(output, host)
        await pause_active(output)


if __name__ == "__main__":
    asyncio.run(main())
