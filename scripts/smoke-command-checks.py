"""Verify authorized command checks, refusals, revocation, and crash recovery on both hosts."""

import asyncio
from contextlib import ExitStack
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import importlib.util
import json
import os
from pathlib import Path
import sqlite3
import tempfile
import threading

spec = importlib.util.spec_from_file_location(
    "general", Path(__file__).with_name("smoke-general-react.py")
)
general = importlib.util.module_from_spec(spec)
spec.loader.exec_module(general)
contracts = general.contracts

GOAL = (
    "Write status.txt in the workspace and let the command verifier check it. "
    "On the first attempt write DRAFT; if the check fails, update status.txt to READY."
)


class Model(contracts.Fixture):
    def answer(self, request):
        if not request.get("tools"):
            return [contracts.text('{"retrieve":false}')]
        messages = request["messages"]
        last = messages[-1]
        if last["role"] != "tool":
            text = str(last.get("content", ""))
            content = "READY\n" if "exited 1" in text or "Round feedback:" in text else "DRAFT\n"
            return [
                contracts.use(
                    f"write-status-{len(messages)}",
                    "write_file",
                    path="status.txt",
                    content=content,
                )
            ]
        return [contracts.text("Updated status.txt for command verification.")]


class Gate(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        raw = self.rfile.read(int(self.headers["Content-Length"]))
        state = self.server
        state.calls += 1
        if state.kill_on_call and state.calls == state.kill_on_call:
            state.paused.set()
            state.release.wait(15)
            try:
                self.send_error(503, "interrupted before response")
            except BrokenPipeError:
                pass
            return
        from http.client import HTTPConnection

        remote = HTTPConnection("127.0.0.1", state.fixture.http.server_port, timeout=20)
        try:
            remote.request("POST", "/chat/completions", raw, {"Content-Type": "application/json"})
            res = remote.getresponse()
            body = res.read()
            self.send_response(res.status)
            self.send_header("Content-Type", res.getheader("Content-Type"))
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        finally:
            remote.close()


def rows(db, query, params=()):
    with sqlite3.connect(db) as conn:
        return conn.execute(query, params).fetchall()


async def run_case(root, host, mode):
    root.mkdir(parents=True)
    home = root / "home"
    home.mkdir()
    db = home / ("state.db" if host == "workbench" else "engine/general/state.db")
    marker = root / "ran.marker"
    if mode == "recover_and_pass":
        criteria = [
            dict(
                kind="commandSucceeds",
                argv=["sh", "-c", "grep -q READY status.txt && echo verified-exit-0"],
            )
        ]
    else:
        criteria = [
            dict(
                kind="commandSucceeds",
                argv=[
                    "sh",
                    "-c",
                    f"test -f status.txt && touch {marker} && echo command-executed",
                ],
            )
        ]
    max_rounds = 3 if mode == "recover_and_pass" else 1
    exec_enabled = mode != "exec_off"
    with ExitStack() as stack:
        gate = stack.enter_context(ThreadingHTTPServer(("127.0.0.1", 0), Gate))
        gate.calls = 0
        gate.kill_on_call = 3 if mode == "recover_and_pass" else None
        gate.paused, gate.release = threading.Event(), threading.Event()
        gate.fixture = Model(root, host, "openai")
        stack.callback(gate.fixture.close)
        threading.Thread(target=gate.serve_forever, daemon=True).start()
        stack.callback(gate.shutdown)
        stack.callback(gate.release.set)
        profile = dict(
            id="test",
            model="fixture",
            provider="ollama",
            key_source="env:JEEVES_CMD_FIXTURE",
            base_url=f"http://127.0.0.1:{gate.server_port}",
            small_model="fixture",
        )
        (home / "models.json").write_text(json.dumps(dict(active="test", profiles=[profile])))
        (home / "settings.json").write_text(
            json.dumps(
                dict(
                    graphWorkflows=False,
                    writeEnabled=True,
                    execEnabled=exec_enabled,
                    approval="on-request",
                    consolidateEvery=1000,
                )
            )
        )
        env = dict(
            JEEVES_WRITE="1",
            JEEVES_EXEC="1" if exec_enabled else "0",
            JEEVES_APPROVAL="on-request",
            JEEVES_GOAL_MAX_ROUNDS=str(max_rounds),
            JEEVES_PLAN="0",
            JEEVES_CMD_FIXTURE="loopback-fixture",
            JEEVES_LLM_TIMEOUT="30",
            JEEVES_LLM_RETRIES="0",
        )
        task = "command-check-task"
        proc = None
        app = None
        reader = None
        command_approvals = []
        command_approval_seen = asyncio.Event()

        async def approvals():
            while True:
                if app:
                    card = await app.approvals.get()
                    tool, preview = card["tool"], card["argsPreview"]
                else:
                    line = await proc.stdout.readline()
                    if not line:
                        return
                    card = json.loads(line)
                    if card.get("event") != "approval":
                        continue
                    tool, preview = card["tool"], card["preview"]
                if tool == "run_command":
                    command_approvals.append(preview)
                    if mode == "revoked":
                        command_approval_seen.set()
                        if app:
                            perm = await app.request(
                                "session/permission/get",
                                dict(sessionId="jeeves-main"),
                            )
                            await app.request(
                                "session/permission/set",
                                dict(
                                    sessionId="jeeves-main",
                                    mode="readOnly",
                                    expectedRevision=perm["revision"],
                                    confirmFullAccess=False,
                                ),
                            )
                            return
                        else:
                            await asyncio.sleep(30)
                            return
                    approve = mode == "recover_and_pass"
                else:
                    approve = True
                if app:
                    try:
                        await app.request(
                            "approval/respond",
                            dict(
                                turnId=card["turnId"],
                                requestId=card["requestId"],
                                version=card["version"],
                                approved=approve,
                                remember="once",
                            ),
                        )
                    except AssertionError:
                        pass
                else:
                    proc.stdin.write(
                        (json.dumps(dict(requestId=card["requestId"], approved=approve)) + "\n").encode()
                    )
                    await proc.stdin.drain()

        async def start(first=False):
            nonlocal proc, app, task, reader
            if host == "workbench":
                app = await general.recovery.App.start(
                    contracts.BINARY, home, root, approval="on-request", extra_env=env
                )
                if first:
                    task = (
                        await app.request(
                            "task/create",
                            dict(
                                sessionId="jeeves-main",
                                title="Command check task",
                                cwd=str(root),
                                maxRounds=max_rounds,
                                acceptance=criteria,
                            ),
                        )
                    )["task"]["id"]
                    await app.request("task/start", dict(taskId=task, message=GOAL))
            else:
                if first:
                    await general.result(
                        await general.engine(
                            home,
                            env,
                            "start",
                            task,
                            "test",
                            GOAL,
                            "--acceptance",
                            json.dumps(criteria),
                        )
                    )
                proc = await general.engine(home, env, "drive", task)
            reader = asyncio.create_task(approvals())

        async def stop(crash=False):
            nonlocal reader, proc, app
            if reader:
                reader.cancel()
                await asyncio.gather(reader, return_exceptions=True)
                reader = None
            if app:
                await app.kill()
                app = None
            if proc:
                if crash:
                    proc.kill()
                    assert await proc.wait() == -9
                else:
                    try:
                        await asyncio.wait_for(proc.wait(), 10)
                    except asyncio.TimeoutError:
                        proc.kill()
                        await proc.wait()
                proc = None

        try:
            await start(first=True)
            if mode == "recover_and_pass":
                await general.recovery.wait_for(lambda: gate.paused.is_set(), "round 2 paused")
                await stop(crash=True)
                gate.kill_on_call = None
                gate.release.set()
                await start(first=False)
                await general.recovery.wait_for(
                    lambda: rows(db, "SELECT status FROM agent_tasks WHERE id=?", (task,)) == [("done",)],
                    f"{host} recover_and_pass done",
                )
                await stop()
                task_rows = rows(
                    db, "SELECT status, checks_json, cwd FROM agent_tasks WHERE id=?", (task,)
                )
                assert len(task_rows) == 1 and task_rows[0][0] == "done", task_rows
                checks = json.loads(task_rows[0][1])
                assert len(checks) == 1 and checks[0]["passed"] is True, checks
                if host == "workbench":
                    log_root = root / "checks"
                else:
                    workspaces = list((home / "engine/general/workspaces").iterdir())
                    assert len(workspaces) == 1, workspaces
                    log_root = workspaces[0] / "checks"
                logs = list(log_root.glob("check-*.log"))
                assert logs and any("verified-exit-0" in p.read_text() for p in logs), logs
                runs = rows(db, "SELECT id, status FROM task_runs WHERE task_id=?", (task,))
                assert runs == [(runs[0][0], "completed")], runs
                receipts = rows(
                    db,
                    "SELECT status FROM task_completions WHERE task_id=? AND status IN ('done','produced_unverified')",
                    (task,),
                )
                assert receipts == [("done",)], receipts
                assert len(command_approvals) == 2, command_approvals
            else:
                if mode == "revoked" and host == "standalone":
                    await asyncio.wait_for(command_approval_seen.wait(), 15)
                    await stop(crash=True)
                    with sqlite3.connect(db) as conn:
                        conn.execute(
                            "UPDATE session_permissions SET mode='readOnly', revision=revision+1 WHERE session_id=?",
                            (task,),
                        )
                        conn.commit()
                    proc = await general.engine(home, env, "resume", task)
                    reader = asyncio.create_task(approvals())
                await general.recovery.wait_for(
                    lambda: rows(db, "SELECT status FROM agent_tasks WHERE id=?", (task,))
                    == [("needs_attention",)],
                    f"{host} {mode} needs_attention",
                )
                await stop()
                assert not marker.exists(), f"{host} {mode} unexpectedly executed command"
                task_rows = rows(
                    db, "SELECT status, checks_json FROM agent_tasks WHERE id=?", (task,)
                )
                assert len(task_rows) == 1 and task_rows[0][0] == "needs_attention", task_rows
                checks = json.loads(task_rows[0][1])
                assert len(checks) == 1 and checks[0]["passed"] is False, checks
                if mode == "exec_off":
                    assert "exec off" in checks[0]["detail"], checks
                    assert command_approvals == []
                elif mode == "denied":
                    assert len(command_approvals) == 1, command_approvals
                elif mode == "revoked":
                    if host == "workbench":
                        assert "permissions changed" in checks[0]["detail"], checks
                    else:
                        assert "Read-only session refuses run_command" in checks[0]["detail"], checks
                receipts = rows(
                    db,
                    "SELECT status FROM task_completions WHERE task_id=? AND status IN ('done','produced_unverified')",
                    (task,),
                )
                assert receipts == [], receipts
            print(f"command-checks {host} {mode}: PASS")
        finally:
            await stop()


async def main():
    with tempfile.TemporaryDirectory(prefix="jeeves-command-checks-") as tmp:
        base = Path(tmp)
        for host in ("standalone", "workbench"):
            for mode in ("exec_off", "denied", "revoked", "recover_and_pass"):
                await run_case(base / f"{host}-{mode}", host, mode)


if __name__ == "__main__":
    asyncio.run(main())
