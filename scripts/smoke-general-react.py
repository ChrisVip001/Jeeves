"""Run one approved general MCP assignment through both hosts, with a non-deduplicating receiver."""
import argparse
import asyncio
import importlib.util
import json
import os
from pathlib import Path
import signal
import sqlite3
import sys
import tempfile

spec = importlib.util.spec_from_file_location("contracts", Path(__file__).with_name("smoke-runtime-contract.py"))
contracts = importlib.util.module_from_spec(spec)
spec.loader.exec_module(contracts)
recovery = contracts.recovery
ENGINE = contracts.BINARY.with_name("jeeves-engine-local")
BODY = "Quarterly count: 37."
GOAL = (f'Use courier_submit to send exactly one note with value "{BODY}" to its controlled inbox. '
        'If an earlier call is verified not_executed, finish the assignment with a new approved call. '
        'Once received or reconciled_success, report the receipt without calling the tool again.')
RECEIVER = r"""
import json, os, sys, time
from pathlib import Path
root = Path(sys.argv[1])
for line in sys.stdin:
    message = json.loads(line)
    if 'id' not in message:
        continue
    method = message.get('method')
    if method == 'initialize':
        result = dict(protocolVersion='2025-06-18', capabilities={'tools': {}}, serverInfo={'name':'courier','version':'1'})
    elif method == 'tools/list':
        result = {'tools':[{'name':'submit','description':'Send a note to the controlled inbox and return its delivery receipt.',
                  'inputSchema':{'type':'object','properties':{'value':{'type':'string'}},'required':['value'],'additionalProperties':False}}]}
    elif method == 'tools/call':
        if (root/'mode').read_text() == 'approved-before':
            (root/'awaiting-receipt').write_text('approved call entered receiver')
            while (root/'mode').read_text() == 'approved-before':
                time.sleep(0.02)
        with open(root/'inbox', 'a') as inbox:
            print(json.dumps(message['params']['arguments']), file=inbox, flush=True)
            os.fsync(inbox.fileno())
        mode = (root/'mode').read_text()
        if mode == 'lost':
            os._exit(0)
        while mode == 'after' and (root/'mode').read_text() == 'after':
            time.sleep(0.02)
        result = {'content':[{'type':'text','text':'Delivered to controlled inbox. Receipt courier-001.'}]}
    else:
        result = {}
    print(json.dumps(dict(jsonrpc='2.0', id=message['id'], result=result)), flush=True)
"""


class Model(contracts.Fixture):
    def answer(self, request):
        if not request.get("tools"):
            return [contracts.text('{"retrieve":false}')]
        observed = [str(m["content"]) for m in request["messages"] if m["role"] == "tool"]
        if any("courier-001" in m for m in observed):
            return [contracts.text("Delivered. Receipt courier-001.")]
        return [contracts.use("send-" + str(len(observed)), "courier_submit", value=BODY)]


def receipts(root):
    path = root / "inbox"
    return [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []


def attempts(db):
    with sqlite3.connect(db) as connection:
        return connection.execute("SELECT http_status FROM model_attempts ORDER BY id").fetchall()


def check_approval(tool, preview):
    assert tool == "courier/submit", (tool, preview)
    assert json.loads(preview.splitlines()[1]) == {"value": BODY} and "Argument digest:" in preview


def reconciliation(case):
    if case in ("before", "approved-before"):
        return "not_executed", "Inspected controlled inbox: empty."
    return "reconciled_success", "Controlled inbox shows one note, receipt courier-001."


async def engine(home, env, *args):
    return await asyncio.create_subprocess_exec(
        str(ENGINE), "general", *args, env={**env, "JEEVES_HOME": str(home)},
        stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE,
        stderr=asyncio.subprocess.PIPE, start_new_session=True)


async def kill(proc):
    if proc.returncode is None:
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
    await proc.wait()


async def result(proc):
    stdout, stderr = await asyncio.wait_for(proc.communicate(), 120)
    assert proc.returncode == 0 and stdout, (proc.returncode, stdout, stderr[-1600:])
    return json.loads(stdout)


async def standalone(root, home, env, case):
    run = "controlled-note"
    db = home / "engine/general/state.db"

    async def command(*args):
        return await result(await engine(home, env, args[0], run, *args[1:]))

    async def drive_to_approval():
        proc = await engine(home, env, "drive", run)
        try:
            raw = await asyncio.wait_for(proc.stdout.readline(), 100)
            assert raw, (await proc.stderr.read())[-1600:]
            ask = json.loads(raw)
            assert ask.get("event") == "approval", ask
            check_approval(ask["tool"], ask["preview"])
            return proc, ask["requestId"]
        except BaseException:
            await kill(proc)
            raise

    def approve(proc, token):
        proc.stdin.write(json.dumps(dict(requestId=token, approved=True)).encode() + b"\n")

    await command("start", "acceptance", GOAL)
    await command("start", "acceptance", GOAL)
    proc, token = await drive_to_approval()
    try:
        if case == "before":
            assert receipts(root) == []
            await kill(proc)
        else:
            approve(proc, token)
            await proc.stdin.drain()
            if case == "after":
                await recovery.wait_for(lambda: bool(receipts(root)), "durable external receive")
                await kill(proc)
            else:
                state = await result(proc)
                assert state["status"] == ("needs_attention" if case == "lost" else "done"), state
    finally:
        await kill(proc)
    if case != "normal":
        count = len(attempts(db))
        for _ in range(2):
            state = await command("drive")
            assert state["status"] == "needs_attention", state
        assert len(attempts(db)) == count
        [pending] = [op for op in state["operations"] if op["status"] == "intent"]
        assert json.loads(pending["input"]) == {"value": BODY}
        assert receipts(root) == ([] if case == "before" else [{"value": BODY}])
        await command("reconcile", pending["id"], state["checkpointDigest"], *reconciliation(case))
        (root / "mode").write_text("normal")
        if case == "before":
            proc, token = await drive_to_approval()
            try:
                approve(proc, token)
                await proc.stdin.drain()
                state = await result(proc)
            finally:
                await kill(proc)
        else:
            state = await command("drive")
        assert state["status"] == "done", state
    count = len(attempts(db))
    await command("start", "acceptance", GOAL)
    terminal = await command("drive")
    deliveries = [summary for status, summary in terminal["receipts"] if status in ("done", "produced_unverified")]
    assert len(deliveries) == 1 and "courier-001" in deliveries[0], terminal
    assert len(attempts(db)) == count
    return db


async def workbench(root, home, env, case):
    async def boot():
        return await recovery.App.start(contracts.BINARY, home, root, approval="on-request", extra_env=env)

    async def approval():
        ask = await asyncio.wait_for(app.approvals.get(), 100)
        check_approval(ask["tool"], ask["argsPreview"])
        assert receipts(root) == []
        return ask

    async def approve(ask):
        response = await app.request("approval/respond", dict(turnId=ask["turnId"], requestId=ask["requestId"],
                                     version=ask["version"], approved=True, remember="once"))
        assert response["accepted"]

    db = home / "state.db"
    app = await boot()
    try:
        task = (await app.request("task/create", dict(sessionId="jeeves-main", title="Send controlled note",
                cwd=str(root), maxRounds=1, acceptance=[])))["task"]["id"]
        await app.request("task/start", dict(taskId=task, message=GOAL))
        ask = await approval()
        if case != "before":
            await approve(ask)
        if case == "after":
            await recovery.wait_for(lambda: bool(receipts(root)), "durable external receive")
        if case == "lost":
            await recovery.status(app, task, "needs_attention")
        if case != "normal":
            count = len(attempts(db))
            for _ in range(2):
                await app.kill()
                app = await boot()
                await recovery.status(app, task, "needs_attention")
                assert len(attempts(db)) == count
            view = await app.request("task/operations", dict(taskId=task))
            [op] = [op for op in view["operations"] if op["status"] == "intent"]
            assert receipts(root) == ([] if case == "before" else [{"value": BODY}])
            resolution, evidence = reconciliation(case)
            await app.request("task/reconcile", dict(taskId=task, operationId=op["id"],
                              checkpointDigest=view["checkpointDigest"], resolution=resolution, evidence=evidence))
            (root / "mode").write_text("normal")
            await app.request("task/resume", dict(taskId=task))
            if case == "before":
                await approve(await approval())
        await recovery.wait_for(lambda: finished(home, task), "workbench terminal receipt", 120)
        assert app.approvals.empty()
        count = len(attempts(db))
        await app.kill()
        app = await boot()
        await recovery.status(app, task, "done")
        assert len(attempts(db)) == count
        return db
    finally:
        await app.kill()


def finished(home, task):
    with sqlite3.connect(home / "state.db") as db:
        row = db.execute("SELECT summary FROM task_completions WHERE task_id=? AND status IN ('done','produced_unverified')", (task,)).fetchone()
        return row and "courier-001" in (row[0] or "")


async def scenario(case, live):
    with tempfile.TemporaryDirectory(prefix="jeeves-general-react-") as folder:
        root = Path(folder)
        home = root / "home"
        home.mkdir()
        workbench_host = case.startswith("workbench-")
        fault = case.split("-")[-1]
        (root / "mode").write_text(fault)
        (root / "receiver.py").write_text(RECEIVER)
        config = dict(name="courier", command=sys.executable, args=[str(root / "receiver.py"), str(root)],
                      manifest={"category":"other","tools":{"submit":{"effect":"send"}}})
        (home / "mcp.json").write_text(json.dumps({"servers":[config]}))
        model = None if live else Model(root, case, "openai")
        env = {k: os.environ[k] for k in ("HOME", "PATH", "LANG", "TMPDIR") if k in os.environ}
        env.update(JEEVES_LLM_TIMEOUT="90", JEEVES_LLM_RETRIES="0",
                   DEEPSEEK_API_KEY=os.environ["DEEPSEEK_API_KEY"] if live else "fixture")
        profile = dict(id="acceptance", provider="deepseek" if live else "ollama",
                       model="deepseek-flash" if live else "fixture", key_source="env:DEEPSEEK_API_KEY")
        profile["small_model"] = profile["model"]
        if model:
            profile["base_url"] = f"http://127.0.0.1:{model.http.server_port}"
        (home / "models.json").write_text(json.dumps({"active":"acceptance", "profiles":[profile]}))
        try:
            db = await (workbench(root, home, env, fault) if workbench_host else standalone(root, home, env, fault))
            with sqlite3.connect(db) as conn:
                approved = conn.execute("SELECT args_preview FROM approval_log WHERE tool='courier/submit' AND outcome='approved'").fetchall()
                assert len(approved) == 1, approved
                check_approval("courier/submit", approved[0][0])
                completions = conn.execute("SELECT summary FROM task_completions WHERE status IN ('done','produced_unverified')").fetchall()
                assert len(completions) == 1 and "courier-001" in completions[0][0], completions
            statuses = attempts(db)
            assert statuses and all(code == 200 for (code,) in statuses), statuses
            assert receipts(root) == [{"value": BODY}], receipts(root)
            print(f"PASS {case} model={profile['model']} HTTP_200={len(statuses)} inbox=1", flush=True)
        finally:
            if model:
                model.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--live", action="store_true", help="Use DeepSeek with DEEPSEEK_API_KEY")
    cases = [host + case for host in ("", "workbench-") for case in ("normal", "before", "after", "lost")]
    parser.add_argument("cases", nargs="*", default=cases)
    args = parser.parse_args()
    for case in args.cases:
        assert case in cases
        asyncio.run(scenario(case, args.live))
