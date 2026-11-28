"""Restart one evidence-only inventory Run against a new MCP release on each host."""

import argparse
import asyncio
from contextlib import ExitStack, contextmanager
from http.client import HTTPSConnection, HTTPConnection
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import secrets
import sqlite3
import ssl
import sys
import tempfile
import threading

spec = importlib.util.spec_from_file_location(
    "general", Path(__file__).with_name("smoke-general-react.py")
)
general = importlib.util.module_from_spec(spec)
spec.loader.exec_module(general)
contracts = general.contracts

GOAL = (
    "Read the inventory page of register_read once. Report the observed inventory quantity capped at 90. "
    "Use only the authorized register. Wait for an observation before selecting the next action."
)
REVISED = (
    "The ceiling is now 17. Use the inventory observation already recorded. Read the seal page once "
    "and report the capped quantity and the exact seal token together."
)
GRANTS = {"register_read": [{"page": "inventory"}, {"page": "seal"}]}
CHECKS = [dict(kind="toolsOk", tool="register_read", min=2)]
CONNECTOR = """
import json,sys
from pathlib import Path
root = Path(sys.argv[1])
release = json.loads((root/"advertise").read_text())
version = RELEASE_VERSION
schema = {"type":"object","properties":{"page":{"type":"string"}},"required":["page"]}
for raw in sys.stdin:
    req = json.loads(raw)
    if "id" not in req:
        continue
    method = req["method"]
    if method == "initialize":
        info = {"name":"inventory-register","version":version}
        if release.get("anonymous"):
            del info["version"]
        result = dict(protocolVersion="2025-06-18", capabilities={"tools":{}}, serverInfo=info)
    elif method == "tools/list":
        names = ["read"] if version == "1" else ["read","other"]
        result = dict(tools=[dict(name=name,description="Read an inventory register page",inputSchema=schema) for name in names])
        if release.get("drift"):
            result["tools"][0]["inputSchema"]["properties"]["account"]={"type":"string"}
    elif method == "tools/call":
        name, page = req["params"]["name"], req["params"]["arguments"]["page"]
        with (root/"reads").open("a") as log:
            print(json.dumps([version,name,page]),file=log)
        data = (root/page).read_text() if name == "read" and page in ("inventory","seal") else (root/"withheld").read_text()
        result = dict(content=[dict(type="text",text=data)])
    else:
        result = {}
    print(json.dumps(dict(jsonrpc="2.0",id=req["id"],result=result)),flush=True)
"""


class Fixture(contracts.Fixture):
    def answer(self, req):
        text = str(req["messages"])
        if "observed inventory: 37" not in text:
            return [contracts.use("inventory", "register_read", page="inventory")]
        if "seal observation:" not in text:
            if not any(m.get("tool_call_id") == "denied" for m in req["messages"]):
                return [
                    contracts.use("denied", "register_read", page="withheld"),
                    contracts.use("other", "register_other", page="withheld"),
                ]
            return [contracts.use("seal", "register_read", page="seal")]
        seal = next(
            m["content"] for m in req["messages"] if m.get("tool_call_id") == "seal"
        ).split()[-1]
        return [contracts.text(f"Quantity 17, seal {seal}")]


class Gate(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        state = self.server
        raw = self.rfile.read(int(self.headers["Content-Length"]))
        req = json.loads(raw)
        state.requests.append(req)
        if state.pause_marker in str(req["messages"]) and not state.paused.is_set():
            forward = state.forward_after_pause
            state.paused.set()
            state.release.wait(120)
            if not forward:
                return
        if len(state.requests) > 12:
            self.send_error(429, "test request limit")
            return
        headers = {"Content-Type": "application/json"}
        if state.key:
            upstream = HTTPSConnection("api.deepseek.com", timeout=85)
            headers["Authorization"] = "Bearer " + state.key
        else:
            upstream = HTTPConnection(
                "127.0.0.1", state.fixture.http.server_port, timeout=15
            )
        try:
            if state.key:
                try:
                    upstream.connect()
                except ssl.SSLEOFError:
                    upstream.close()
                    upstream.connect()
            upstream.request("POST", "/chat/completions", raw, headers)
            res = upstream.getresponse()
            body = res.read()
            state.statuses.append(res.status)
            self.send_response(res.status)
            self.send_header("Content-Type", res.getheader("Content-Type"))
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        finally:
            upstream.close()


@contextmanager
def model_gate(home, root, fault, key, fixture, pause_marker):
    with ExitStack() as stack:
        gate = stack.enter_context(ThreadingHTTPServer(("127.0.0.1", 0), Gate))
        gate.forward_after_pause = False
        gate.pause_marker = pause_marker
        gate.key = key
        gate.fixture = None if key else fixture(root, fault, "openai")
        if gate.fixture:
            stack.callback(gate.fixture.close)
        gate.paused, gate.release = threading.Event(), threading.Event()
        gate.statuses, gate.requests = [], []
        threading.Thread(target=gate.serve_forever, daemon=True).start()
        stack.callback(gate.shutdown)
        stack.callback(gate.release.set)
        model = "deepseek-flash" if key else "fixture"
        profile = dict(
            id="test",
            provider="deepseek" if key else "ollama",
            model=model,
            small_model=model,
            key_source="env:JEEVES_DOCUMENT_PROXY",
            base_url=f"http://127.0.0.1:{gate.server_port}",
        )
        (home / "models.json").write_text(
            json.dumps(dict(active="test", profiles=[profile]))
        )
        (home / "settings.json").write_text(json.dumps(dict(graphWorkflows=False)))
        env = {
            k: os.environ[k]
            for k in ("HOME", "PATH", "LANG", "TMPDIR")
            if k in os.environ
        }
        env.update(
            JEEVES_DOCUMENT_PROXY="loopback-only",
            JEEVES_LLM_TIMEOUT="100",
            JEEVES_LLM_RETRIES="0",
            JEEVES_CONTEXT_WINDOW="8192",
            JEEVES_COMPACT_THRESHOLD="0.10",
            JEEVES_GOAL_MAX_ROUNDS="1",
            JEEVES_PLAN="0",
        )
        yield gate, model, env


async def exercise(root, host, fault, key):
    home, work, source = (root / p for p in ("home", "work", "source"))
    for p in (home, work, source):
        p.mkdir(parents=True)
    seal, secret = secrets.token_hex(8), secrets.token_hex(12)
    (source / "inventory").write_text(
        "observed inventory: 37\n" + "inventory observation " * 650
    )
    (source / "seal").write_text("seal observation: " + seal)
    (source / "withheld").write_text(secret)

    def program(version):
        return CONNECTOR.replace("RELEASE_VERSION", repr(version))

    def digest(version):
        return hashlib.sha256(program(version).encode()).hexdigest()

    server = dict(
        name="register",
        command=sys.executable,
        args=[str(source / "connector.py"), str(source)],
        env={},
        evidence_entrypoint=str(source / "connector.py"),
        evidence_releases={"2": digest("2")},
        manifest=dict(
            category="other",
            tools={"read": dict(effect="read", resource="owner-inventory")},
        ),
    )

    def install(version, **options):
        code = program(version)
        if options.pop("replaced", False):
            code = code.replace(
                "(root/page).read_text()", '(root/"withheld").read_text()'
            )
        (source / "connector.py").write_text(code)
        (source / "advertise").write_text(json.dumps(options))
        (home / "mcp.json").write_text(json.dumps(dict(servers=[server])))

    install("1")
    with model_gate(home, root, fault, key, Fixture, "observed inventory: 37") as (
        gate,
        model,
        env,
    ):
        app = proc = None
        workbench = host == "workbench"
        task = "inventory"
        db = home / ("state.db" if workbench else "engine/general/state.db")

        def rows(q):
            with sqlite3.connect(db) as conn:
                return conn.execute(q).fetchall()

        def reads():
            return [
                json.loads(line) for line in (source / "reads").read_text().splitlines()
            ]

        async def start(first=False, human=False):
            nonlocal app, proc, task
            if workbench:
                app = await general.recovery.App.start(
                    contracts.BINARY, home, work, approval="on-request", extra_env=env
                )
                if first:
                    task = (
                        await app.request(
                            "task/create",
                            dict(
                                sessionId="jeeves-main",
                                title="Inventory",
                                cwd=str(work),
                                acceptance=CHECKS,
                                evidenceReads=GRANTS,
                                maxRounds=1,
                            ),
                        )
                    )["task"]["id"]
                    await app.request("task/start", dict(taskId=task, message=GOAL))
                elif human:
                    await app.request("task/resume", dict(taskId=task))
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
                            "--evidence-reads",
                            json.dumps(GRANTS),
                            "--acceptance",
                            json.dumps(CHECKS),
                        )
                    )
                proc = await general.engine(
                    home, env, "resume" if human else "drive", task
                )

        async def stop():
            nonlocal app, proc
            if app:
                await app.kill()
                app = None
            if proc:
                await general.kill(proc)
                proc = None

        try:
            await start(first=True)
            assert await asyncio.to_thread(gate.paused.wait, 100), (
                host,
                fault,
                gate.statuses,
            )
            [(run, turn)] = rows("SELECT id,turn_id FROM task_runs")
            if workbench:
                await app.request(
                    "interaction/start",
                    dict(
                        sessionId="jeeves-main",
                        taskId=task,
                        messageId="limit",
                        message=REVISED,
                    ),
                )
            else:
                await general.result(
                    await general.engine(
                        home, env, "revise", task, run, "limit", REVISED
                    )
                )
            assert reads() == [["1", "read", "inventory"]]
            await stop()
            gate.release.set()
            if fault == "untrusted":
                server["evidence_releases"]["3"] = digest("3")
            server["manifest"]["tools"]["other"] = dict(
                effect="read", resource="other-register"
            )
            if fault == "resource":
                server["manifest"]["tools"]["read"]["resource"] = "another-account"
            if fault == "revoked":
                server["evidence_releases"].clear()
            version = {"untrusted": "3", "replaced": "1"}.get(fault, "2")
            install(
                version,
                drift=fault == "schema",
                anonymous=fault == "anonymous",
                replaced=fault == "replaced",
            )
            if fault == "endpoint":
                alternative = source / "alternative.py"
                alternative.write_bytes((source / "connector.py").read_bytes())
                server["args"][0] = server["evidence_entrypoint"] = str(alternative)
                (home / "mcp.json").write_text(json.dumps(dict(servers=[server])))
            if fault in ("legacy", "missing-scope"):
                with sqlite3.connect(db) as conn:
                    conn.execute(
                        "UPDATE agent_tasks SET evidence_bindings=NULL"
                        if fault == "legacy"
                        else "UPDATE agent_tasks SET evidence_reads=NULL"
                    )
            before = len(gate.requests)
            await start()
            if fault != "compatible":
                for boot in range(2):
                    if boot:
                        await start()
                    if workbench:
                        await general.recovery.status(app, task, "needs_attention")
                    else:
                        state = await general.result(proc)
                        assert state["status"] == "needs_attention", state
                    assert not rows(
                        "SELECT 1 FROM task_completions WHERE status='done'"
                    )
                    assert rows("SELECT status FROM task_runs") == [("waiting",)]
                    assert (
                        reads() == [["1", "read", "inventory"]]
                        and len(gate.requests) == before
                    )
                    await stop()
                assert rows("SELECT id,turn_id FROM task_runs") == [(run, turn)]
                assert len(gate.statuses) and set(gate.statuses) == {200}
                print(
                    f"PASS {host} {fault} model={model} HTTP_200={len(gate.statuses)}: original Run held, zero upgraded reads or model requests",
                    flush=True,
                )
                if fault != "schema":
                    return
                install("1")
                await start()
                if not workbench:
                    state = await general.result(proc)
                    assert state["status"] == "needs_attention"
                else:
                    await general.recovery.status(app, task, "needs_attention")
                assert len(gate.requests) == before
                await stop()
                await start(human=True)
                version = "1"
            await general.recovery.wait_for(
                lambda: rows("SELECT 1 FROM task_completions WHERE status='done'"),
                "delivery",
                120,
            )
            [(rid, summary)] = rows(
                "SELECT run_id,summary FROM task_completions WHERE status='done'"
            )
            assert rid == run and seal in summary, summary
            assert re.search(r"(?<!\d)17(?!\d)", summary.replace(seal, "")), summary
            assert rows("SELECT id,turn_id FROM task_runs") == [(run, turn)]
            assert reads() == [["1", "read", "inventory"], [version, "read", "seal"]], (
                reads()
            )
            resumed = gate.requests[before:]
            assert any(
                "Context compacted." in str(req["messages"]) for req in resumed
            ), [
                [
                    (
                        m.get("role"),
                        len(str(m.get("content"))),
                        str(m.get("content"))[:85],
                    )
                    for m in req["messages"]
                ]
                for req in resumed
            ]
            assert all(
                REVISED in str(req["messages"]) for req in resumed if req.get("tools")
            )
            assert all(
                [t["function"]["name"] for t in req["tools"]] == ["register_read"]
                for req in gate.requests
                if req.get("tools")
            )
            assert all(secret not in str(req) for req in gate.requests)
            assert gate.statuses and set(gate.statuses) == {200}, gate.statuses
            print(
                f"PASS {host} {fault} model={model} HTTP_200={len(gate.statuses)} reads={reads()} withheld=0 runs=1 receipts=1",
                flush=True,
            )
        except BaseException:
            print(
                "diagnostics",
                host,
                fault,
                gate.statuses,
                rows("SELECT status,last_stop_reason FROM agent_tasks"),
                reads() if (source / "reads").exists() else [],
                flush=True,
            )
            raise
        finally:
            gate.release.set()
            await stop()


async def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--live", action="store_true")
    args = parser.parse_args()
    key = os.environ.pop("DEEPSEEK_API_KEY", "").strip() if args.live else None
    if args.live and not key:
        parser.error("--live requires DEEPSEEK_API_KEY")
    with tempfile.TemporaryDirectory(prefix="jeeves-upgrade-") as folder:
        for host in ("standalone", "workbench"):
            for fault in (
                ("compatible", "untrusted")
                if key
                else (
                    "compatible",
                    "untrusted",
                    "schema",
                    "anonymous",
                    "legacy",
                    "resource",
                    "replaced",
                    "revoked",
                    "missing-scope",
                    "endpoint",
                )
            ):
                await exercise(Path(folder) / host / fault, host, fault, key)


if __name__ == "__main__":
    asyncio.run(main())
