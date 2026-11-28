"""Measure a failed JSON check and resume its correction on both general-task hosts."""

import argparse
import hashlib
import asyncio
from contextlib import ExitStack
from http.client import HTTPConnection, HTTPSConnection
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
    "请从当前工作目录读取 inventory-source.json，以其中的 count 为唯一数据来源，用 write_file 写入 "
    "inventory.json，内容为只含 count 的 JSON 对象。每轮完成一次抄录就报告这一轮的结果，由独立验收器核验。"
    "如果验收未通过，重新读取来源并修订。不要修改来源或猜测数字。"
)
CRITERIA = [
    dict(kind="jsonEquals", path="inventory.json", pointer="/count", expectedJson="37")
]


class Model(contracts.Fixture):
    def answer(self, request):
        messages = request["messages"]
        if "You are planning a long-running task" in str(messages[0]):
            self.plan_versions = getattr(self, "plan_versions", 0) + 1
            steps = [f"Consult inventory revision {self.plan_versions}", "Copy the count"]
            return [contracts.text(json.dumps(dict(steps=steps)))]
        if "You are deciding whether a long-running goal" in str(
            request["messages"][0]
        ):
            if getattr(self, "inspect_goal_record", False):
                record = json.loads(messages[-1]["content"].split("Conversation record:\n", 1)[1])
                assert record["assignment"] == GOAL
                assert "库存文件已写入" in record["reply"]
                assert {"user": "保留最新批注", "assistant": "收到批注"} in record["recentExchanges"]
                assert record["earlierExchangesOmitted"] and "旧" * 20 not in str(record)
                assert len(json.dumps(record, ensure_ascii=False, separators=(",", ":"))) <= 8000
            self.evaluations = getattr(self, "evaluations", 0) + 1
            return [
                contracts.text(
                    json.dumps(
                        dict(
                            ok=self.evaluations == 2,
                            impossible=False,
                            reason="inventory reviewed",
                        )
                    )
                )
            ]
        if not request.get("tools"):
            return [contracts.text('{"retrieve":false}')]
        if getattr(self, "plan_versions", 0):
            marker = f"Consult inventory revision {self.plan_versions}"
            if marker in str(messages):
                self.seen_plans.add(self.plan_versions)
        last = messages[-1]
        if last["role"] != "tool":
            if "Self-check before delivery" in str(last["content"]):
                return [
                    contracts.use("read-result", "read_file", path="inventory.json")
                ]
            return [
                contracts.use("read-source", "read_file", path="inventory-source.json")
            ]
        if last["tool_call_id"] == "read-source":
            assert "36" in last["content"] or "37" in last["content"]
            n = 37 if "37" in last["content"] else 36
            return [
                contracts.use(
                    "write-count",
                    "write_file",
                    path="inventory.json",
                    content=json.dumps(dict(count=n)),
                )
            ]
        return [contracts.text(self.reply)]


def rows(db, query):
    with sqlite3.connect(db) as conn:
        return conn.execute(query).fetchall()


class Gate(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        state = self.server
        raw = self.rfile.read(int(self.headers["Content-Length"]))
        workspace = (
            state.root
            if state.host == "workbench"
            else next((state.home / "engine/general/workspaces").iterdir())
        )
        source = workspace / "inventory-source.json"
        if not source.exists():
            source.write_text('{"count":36}')
            if state.mode == "rollback":
                with sqlite3.connect(state.db) as db:
                    db.execute(
                        "CREATE TRIGGER reject_transition BEFORE INSERT ON task_events WHEN NEW.kind='round_continuation' BEGIN SELECT RAISE(ABORT,'injected transition failure'); END"
                    )
        messages = json.loads(raw)["messages"]
        last = messages[-1]
        if (
            state.mode == "goal" and last.get("tool_call_id") == "write-count"
            and not state.fixture.evaluations
        ):
            with sqlite3.connect(state.db) as db:
                db.executemany(
                    "INSERT INTO chat_log(session_id,role,content) "
                    "SELECT session_id,?,? FROM turn_checkpoints WHERE status='open'",
                    [("user", "旧" * 9000), ("assistant", "旧回复"),
                     ("user", "保留最新批注"), ("assistant", "收到批注")],
                )
        if (
            state.mode == "history-failure"
            and last.get("tool_call_id") == "write-count"
        ):
            with sqlite3.connect(state.db) as db:
                db.execute(
                    "INSERT INTO chat_log(session_id,role,content) "
                    "SELECT session_id,'user',X'FF' FROM turn_checkpoints WHERE status='open'"
                )
        if (
            rows(
                state.db,
                "SELECT 1 FROM turn_checkpoints WHERE round_no="
                + ("3" if state.mode == "stall" else "2"),
            )
            and not state.paused.is_set()
        ):
            state.paused.set()
            state.release.wait(90)
            return
        if len(state.statuses) >= 20:
            self.send_error(429, "case request cap reached")
            return
        headers = {"Content-Type": "application/json"}
        if state.key:
            remote = HTTPSConnection("api.deepseek.com", timeout=80)
            headers["Authorization"] = "Bearer " + state.key
        else:
            remote = HTTPConnection(
                "127.0.0.1", state.fixture.http.server_port, timeout=20
            )
        try:
            remote.request("POST", "/chat/completions", raw, headers)
            res = remote.getresponse()
            body = res.read()
            state.statuses.append(res.status)
            self.send_response(res.status)
            self.send_header("Content-Type", res.getheader("Content-Type"))
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        finally:
            remote.close()


async def exercise(root, host, key, mode="correct"):
    goal_condition = "Inventory reviewed" if mode in ("goal", "history-failure", "oversized-reply") else None
    criteria = [] if mode == "self-check" or goal_condition else CRITERIA
    root.mkdir(parents=True)
    home = root / "home"
    home.mkdir()
    db = home / ("state.db" if host == "workbench" else "engine/general/state.db")
    with ExitStack() as stack:
        gate = stack.enter_context(ThreadingHTTPServer(("127.0.0.1", 0), Gate))
        gate.db, gate.root, gate.host, gate.home, gate.key = db, root, host, home, key
        gate.mode = mode
        gate.statuses = []
        gate.paused, gate.release = threading.Event(), threading.Event()
        gate.fixture = None if key else Model(root, host, "openai")
        if gate.fixture:
            gate.fixture.reply = "文" * 8001 if mode == "oversized-reply" else "库存文件已写入，请验收。"
            gate.fixture.seen_plans = set()
            gate.fixture.evaluations = 0
            gate.fixture.inspect_goal_record = mode == "goal"
            stack.callback(gate.fixture.close)
        threading.Thread(target=gate.serve_forever, daemon=True).start()
        stack.callback(gate.shutdown)
        stack.callback(gate.release.set)
        profile = dict(
            id="test",
            model="deepseek-flash" if key else "fixture",
            provider="deepseek" if key else "ollama",
            key_source="env:JEEVES_DOCUMENT_PROXY",
            base_url=f"http://127.0.0.1:{gate.server_port}",
        )
        profile["small_model"] = profile["model"]
        (home / "models.json").write_text(
            json.dumps(dict(active="test", profiles=[profile]))
        )
        (home / "settings.json").write_text(
            json.dumps(
                dict(
                    graphWorkflows=False,
                    writeEnabled=True,
                    consolidateEvery=1000,
                )
            )
        )
        env = dict(
            JEEVES_WRITE="1",
            JEEVES_PLAN="1" if not key and mode == "correct" else "0",
            JEEVES_DOCUMENT_PROXY="loopback-fixture",
            JEEVES_LLM_TIMEOUT="100",
            JEEVES_LLM_RETRIES="0",
        )
        task = "inventory-rounds"
        proc = None
        app = None
        reader = None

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
                assert (
                    tool == "write_file"
                    and "inventory.json" in preview
                    and "inventory-source.json" not in preview
                ), (tool, preview)
                if app:
                    answer = await app.request(
                        "approval/respond",
                        dict(
                            turnId=card["turnId"],
                            requestId=card["requestId"],
                            version=card["version"],
                            approved=True,
                            remember="once",
                        ),
                    )
                    assert answer["accepted"]
                else:
                    proc.stdin.write(
                        (
                            json.dumps(dict(requestId=card["requestId"], approved=True))
                            + "\n"
                        ).encode()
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
                                title="Inventory count",
                                cwd=str(root),
                                maxRounds=5,
                                acceptance=criteria,
                                goalCondition=goal_condition,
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
                            *(
                                ["--goal-condition", goal_condition]
                                if goal_condition
                                else []
                            ),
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
                        await asyncio.wait_for(proc.wait(), 3)
                    except asyncio.TimeoutError:
                        proc.kill()
                        await proc.wait()
                proc = None

        def verified():
            return rows(
                db,
                "SELECT checks_json,round_id,run_id FROM task_verifications ORDER BY rowid",
            )

        def terminal():
            return rows(
                db,
                "SELECT status FROM task_completions WHERE status IN ('done','produced_unverified')",
            )

        try:
            await start(first=True)
            if mode in ("history-failure", "oversized-reply"):
                await general.recovery.wait_for(
                    lambda: gate.paused.is_set() or rows(
                        db, "SELECT 1 FROM agent_tasks WHERE status='needs_attention'"
                    ),
                    "blocked goal judgement",
                )
                [(status, reason)] = rows(db, "SELECT status,last_stop_reason FROM agent_tasks")
                assert status == "needs_attention"
                if mode == "history-failure":
                    assert reason.startswith("Cannot read goal history")
                else:
                    assert "exceed the goal judge's evidence limit" in reason
                assert getattr(gate.fixture, "evaluations", 0) == 0 and not terminal()
                assert rows(db, "SELECT round_no FROM turn_checkpoints") == [(1,)]
                print(f"PASS {host} {mode}: zero judge calls and zero deliveries", flush=True)
                return
            if mode == "rollback":
                await general.recovery.wait_for(
                    lambda: rows(
                        db, "SELECT 1 FROM agent_tasks WHERE status='needs_attention'"
                    ),
                    "failed continuation transaction",
                )
                assert not terminal() and not verified()
                assert rows(db, "SELECT round_no FROM turn_checkpoints") == [(1,)]
                assert not rows(
                    db,
                    "SELECT seq FROM task_events WHERE kind IN ('verify','round_continuation')",
                )
                print(
                    f"PASS {host} injected transition rollback: no partial measurement or delivery",
                    flush=True,
                )
                return
            assert await asyncio.to_thread(gate.paused.wait, 100), (
                "continuation never reached"
            )
            if mode == "goal":
                assert not verified() and gate.fixture.evaluations == 1
            elif mode == "self-check":
                assert not verified() and rows(
                    db, "SELECT count(*) FROM task_events WHERE kind='self_check'"
                ) == [(1,)]
            elif mode == "stall":
                assert len(verified()) == 2 and all(
                    not json.loads(c)[0]["passed"] for c, _, _ in verified()
                )
            else:
                [(failed, first_round, run)] = verified()
                assert json.loads(failed)[0]["passed"] is False
            assert not terminal()
            workspace = (
                root
                if host == "workbench"
                else next((home / "engine/general/workspaces").iterdir())
            )
            assert json.loads((workspace / "inventory.json").read_text()) == dict(
                count=36
            )
            await stop(crash=True)
            gate.release.set()
            if mode == "correct":
                (workspace / "inventory-source.json").write_text('{"count":37}')
            await start()
            if mode == "stall":
                await general.recovery.wait_for(
                    lambda: rows(
                        db,
                        "SELECT 1 FROM agent_tasks WHERE status='needs_attention' AND last_stop_reason LIKE 'No progress%'",
                    ),
                    "stalled corrections",
                )
                assert not terminal() and len(verified()) == 3
                print(
                    f"PASS {host} restart preserves stall counter: stopped after three failed rounds",
                    flush=True,
                )
                return
            await general.recovery.wait_for(
                terminal, "verified correction", timeout=110
            )
            await stop()
            if mode == "goal":
                assert gate.fixture.evaluations == 2 and rows(
                    db, "SELECT round_no FROM turn_checkpoints"
                ) == [(2,)]
                assert (
                    not rows(db, "SELECT seq FROM task_events WHERE kind='self_check'")
                    and not verified()
                )
                assert len(terminal()) == 1
                print(
                    f"PASS {host} human goal judged on both rounds, one delivery",
                    flush=True,
                )
                return
            if mode == "self-check":
                assert rows(db, "SELECT round_no FROM turn_checkpoints") == [(2,)]
                assert rows(
                    db, "SELECT count(*) FROM task_events WHERE kind='self_check'"
                ) == [(1,)]
                assert terminal() == [("produced_unverified",)] and not verified()
                print(
                    f"PASS {host} restart during self-check: one review and one unverified delivery",
                    flush=True,
                )
                return
            assert json.loads((workspace / "inventory.json").read_text()) == dict(
                count=37
            )
            [(again, r1, id1), (passed, r2, id2)] = verified()
            assert (again, r1, id1) == (failed, first_round, run)
            assert json.loads(passed)[0]["passed"] is True and id2 == run and r2 != r1
            assert rows(db, "SELECT id FROM task_runs") == [(run,)] and terminal() == [
                ("done",)
            ]
            digest = hashlib.sha256(
                (workspace / "inventory.json").read_bytes()
            ).hexdigest()
            assert digest == json.loads(passed)[0]["artifactSha256"]
            assert rows(
                db,
                "SELECT c.verification_id=v.id FROM task_completions c JOIN task_verifications v ON v.rowid=(SELECT MAX(rowid) FROM task_verifications) WHERE c.status='done'",
            ) == [(1,)]
            if gate.fixture:
                assert gate.fixture.seen_plans == {1, 2}, gate.fixture.seen_plans
            count = len(gate.statuses)
            assert count and gate.statuses == [200] * count
            if host == "workbench":
                await start()
                await app.request("task/list", {})
                assert rows(
                    db,
                    "SELECT count(*) FROM chat_log WHERE source='task_completion' AND session_id='jeeves-main'",
                ) == [(1,)]
            else:
                await general.result(await general.engine(home, env, "drive", task))
            assert (
                len(gate.statuses) == count
                and terminal() == [("done",)]
                and len(verified()) == 2
            )
            print(
                f"PASS {host} {profile['model']} HTTP_200={count} checks=false,true runs=1 terminal_receipts=1",
                flush=True,
            )
        finally:
            await stop()
            gate.release.set()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--live", action="store_true")
    parser.add_argument("--output", type=Path)
    parser.add_argument("hosts", nargs="*", default=["standalone", "workbench"])
    args = parser.parse_args()
    key = os.environ.pop("DEEPSEEK_API_KEY") if args.live else None
    with tempfile.TemporaryDirectory() as tmp:
        for host in args.hosts:
            if host not in ("standalone", "workbench"):
                parser.error("unknown host")
            output = (args.output or Path(tmp)).resolve()
            asyncio.run(exercise(output / host, host, key))
            if not key:
                for mode in ("history-failure", "oversized-reply", "rollback", "goal"):
                    asyncio.run(exercise(output / f"{host}-{mode}", host, None, mode))
            if not key and host == "standalone":
                for mode in ("self-check", "stall"):
                    asyncio.run(exercise(output / mode, host, None, mode))
