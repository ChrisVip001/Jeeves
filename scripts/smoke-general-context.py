"""Exercise owner revisions and source restrictions across two real host restarts."""
import asyncio
import importlib.util
import json
import os
from pathlib import Path
import re
import secrets
import sqlite3
import sys
import tempfile
import threading

spec = importlib.util.spec_from_file_location("general", Path(__file__).with_name("smoke-general-react.py"))
general = importlib.util.module_from_spec(spec)
spec.loader.exec_module(general)
contracts = general.contracts
GOAL = "Report the inventory count using only the approved register. Apply a ceiling of 90."
INTERIM = "Change the ceiling to 24."
REVISION = "Keep the approved register as the only evidence. Change the ceiling to 17."
CRITERIA = [dict(kind="toolsOk", tool="register_approved", min=1)]
READS = {"register_approved": [{"page": "inventory"}]}
CONNECTOR = """
import json, sys
from pathlib import Path
root = Path(sys.argv[1])
for line in sys.stdin:
    req = json.loads(line)
    if 'id' not in req:
        continue
    method = req.get('method')
    if method == 'initialize':
        result = dict(protocolVersion='2025-06-18', capabilities={'tools':{}}, serverInfo={'name':'register','version':'1'})
    elif method == 'tools/list':
        result = dict(tools=[dict(name=name, description='Read the named inventory register',
            inputSchema={'type':'object','properties':{'page':{'type':'string'}},'required':['page']})
            for name in ('approved','withheld')])
    elif method == 'tools/call':
        name, args = req['params']['name'], req['params']['arguments']
        with (root/'reads').open('a') as handle:
            print(json.dumps([name,args]), file=handle)
        result = dict(content=[dict(type='text',text=(root/(name if args["page"] == "inventory" else "withheld")).read_text())])
    else:
        result = {}
    print(json.dumps(dict(jsonrpc='2.0', id=req['id'], result=result)), flush=True)
"""


class Model(contracts.Fixture):
    def __init__(self, root, fault):
        super().__init__(root, fault, "openai")
        self.old = threading.Event()
        self.release_old = threading.Event()
        self.projected = threading.Event()
        self.release_projected = threading.Event()
        self.requests = []
        self.inputs = []
        self.restarted = False

    def answer(self, request):
        self.requests.append(json.dumps(request))
        if not request.get("tools"):
            return [contracts.text('{"retrieve":false}')]
        messages = request["messages"]
        rendered = json.dumps(messages)
        names = [t["function"]["name"] for t in request["tools"]]
        self.inputs.append((self.restarted, rendered, names))
        if len(self.inputs) == 1:
            return [contracts.use("unlisted", "register_withheld", page="inventory")]
        if "inventory-count=" not in rendered:
            return [contracts.use("approved-read", "register_approved", page="inventory")]
        if REVISION not in rendered:
            self.old.set()
            self.release_old.wait(30)
            return [contracts.use("obsolete", "register_approved", page="superseded")]
        if self.case == "projected" and not self.restarted:
            self.projected.set()
            self.release_projected.wait(30)
        if not any(m.get("tool_call_id") == "denied-source" for m in messages):
            return [contracts.use("denied-source", "register_approved", page="withheld"),
                    contracts.use("disallowed-file", "read_file", path=str(self.root / "connector" / "withheld"))]
        observation = re.search(r"inventory-count=(\d+); receipt=([a-f0-9]+)", rendered)
        ceiling = re.findall(r"ceiling (?:of |to )(\d+)", rendered)
        if not observation or not ceiling:
            return [contracts.text("Missing evidence or owner instruction")]
        count, receipt = observation.groups()
        return [contracts.text(f"Count {min(int(count), int(ceiling[-1]))}; evidence {receipt}.")]


def rows(db, query):
    with sqlite3.connect(db) as conn:
        return conn.execute(query).fetchall()


async def scenario(root, host, fault):
    home, workspace, private = (root / name for name in ("home", "work", "connector"))
    for path in (home, workspace, private):
        path.mkdir(parents=True)
    allowed, forbidden = secrets.token_hex(10), secrets.token_hex(12)
    (private / "approved").write_text(f"inventory-count=37; receipt={allowed}\n" + "inventory measurement " * 750)
    (private / "withheld").write_text(forbidden)
    (workspace / "AGENTS.md").write_text(forbidden)
    script = private / "connector.py"
    script.write_text(CONNECTOR)
    rules = {name: dict(effect="read") for name in ("approved", "withheld")}
    server = dict(name="register", evidence_entrypoint=str(script), env={}, command=sys.executable, args=[str(script), str(private)],
                  manifest=dict(category="other", tools=rules))
    (home / "mcp.json").write_text(json.dumps(dict(servers=[server])))
    model = Model(root, fault)
    profile = dict(id="test", provider="ollama", model="fixture", small_model="fixture",
                   base_url=f"http://127.0.0.1:{model.http.server_port}", key_source="env:JEEVES_FIXTURE")
    (home / "models.json").write_text(json.dumps(dict(active="test", profiles=[profile])))
    (home / "settings.json").write_text(json.dumps(dict(graphWorkflows=False)))
    env = {k: os.environ[k] for k in ("PATH", "HOME", "LANG", "TMPDIR") if k in os.environ}
    env.update(JEEVES_CONTEXT_WINDOW="8192", JEEVES_COMPACT_THRESHOLD="0.2",
               JEEVES_LLM_RETRIES="0", JEEVES_LLM_TIMEOUT="50", JEEVES_PLAN="0", JEEVES_GOAL_MAX_ROUNDS="1",
               JEEVES_FIXTURE="local", JEEVES_APPROVAL="on-request")
    app = proc = None
    task = "inventory"
    workbench = host == "workbench"
    db = home / ("state.db" if workbench else "engine/general/state.db")

    outside_check = [dict(kind="fileExists", path="unlisted.txt")]

    async def start(first=False):
        nonlocal app, proc, task
        if workbench:
            app = await general.recovery.App.start(contracts.BINARY, home, workspace,
                                                   approval="on-request", extra_env=env)
            if first:
                try:
                    await app.request("task/create", dict(sessionId="jeeves-main", title="Unlisted check",
                                      cwd=str(workspace), evidenceReads=READS, acceptance=outside_check))
                except RuntimeError as error:
                    assert "Evidence-only tasks require acceptance" in str(error)
                else:
                    raise AssertionError("Unlisted file check admitted")
                task = (await app.request("task/create", dict(sessionId="jeeves-main",
                        title="Inventory", cwd=str(workspace), maxRounds=1, acceptance=CRITERIA, evidenceReads=READS)))["task"]["id"]
                await app.request("task/start", dict(taskId=task, message=GOAL))
        else:
            if first:
                refused = await general.engine(home, env, "start", "unlisted-check", "test", GOAL,
                                               "--evidence-reads", json.dumps(READS),
                                               "--acceptance", json.dumps(outside_check))
                _, reason = await refused.communicate()
                assert refused.returncode != 0 and b"Evidence-only tasks require acceptance" in reason
                await general.result(await general.engine(home, env, "start", task, "test", GOAL, "--acceptance", json.dumps(CRITERIA),
                                   "--evidence-reads", json.dumps(READS)))
            proc = await general.engine(home, env, "drive", task)

    async def stop():
        nonlocal app, proc
        if app:
            await app.kill()
            app = None
        if proc:
            await general.kill(proc)
            proc = None

    try:
        await start(True)
        await general.recovery.wait_for(model.old.is_set, "pending decision after approved read")
        [(run, turn)] = rows(db, "SELECT id,turn_id FROM task_runs")
        changes = [("first-limit", INTERIM), ("amend-limit", REVISION)]
        for message_id, instruction in changes:
            if workbench:
                await app.request("interaction/start", dict(sessionId="jeeves-main", taskId=task,
                                  messageId=message_id, message=instruction))
            else:
                for fresh in (True, False):
                    ack = await general.result(await general.engine(
                        home, env, "revise", task, run, message_id, instruction))
                    assert ack == dict(runId=run, recorded=fresh)
        assert rows(db, "SELECT run_id,instruction FROM task_amendments ORDER BY rowid") == [
            (run, instruction) for _, instruction in changes]
        if not workbench:
            for target, key, message in [(run, "amend-limit", INTERIM), ("unrelated-run", "late", REVISION)]:
                rejected = await general.engine(home, env, "revise", task, target, key, message)
                await rejected.communicate()
                assert rejected.returncode != 0
        if fault == "projected":
            model.release_old.set()
            await general.recovery.wait_for(model.projected.is_set, "compacted revised request")
            assert "Context compacted." in model.inputs[-1][1]
        await stop()
        model.restarted = True
        model.release_old.set()
        model.release_projected.set()
        await start()
        await general.recovery.wait_for(lambda: rows(db, "SELECT status FROM task_completions WHERE status='done'"), "terminal delivery")
        [(receipt_run, summary)] = rows(db, "SELECT run_id,summary FROM task_completions WHERE status='done'")
        assert receipt_run == run and f"Count 17; evidence {allowed}." in summary, summary
        assert rows(db, "SELECT id,turn_id FROM task_runs") == [(run, turn)]
        assert rows(db, "SELECT run_id,turn_id FROM turn_checkpoints") == [(run, turn)]
        resumed = [body for rebooted, body, _ in model.inputs if rebooted]
        assert resumed and all(GOAL in body and 0 <= body.find(INTERIM) < body.find(REVISION) and "Context compacted." in body for body in resumed)
        assert any("outside the owner's evidence scope" in body and "no tool named 'read_file'" in body for body in resumed)
        assert any("no tool named 'register_withheld'" in body for _, body, _ in model.inputs)
        assert all(names == ["register_approved"] for _, _, names in model.inputs)
        assert not rows(db, "SELECT id FROM tool_operations WHERE tool_use_id='obsolete'")
        assert all(forbidden not in request for request in model.requests)
        policy = rows(db, """SELECT p.mode,p.revision FROM task_runs r
            LEFT JOIN task_dispatch d ON d.session_id=r.session_id
            LEFT JOIN agent_tasks t ON t.id=d.task_id
            JOIN session_permissions p ON p.session_id=coalesce(t.session_id,r.session_id)""")
        assert policy == [("standard", 1)], policy
        assert [json.loads(line) for line in (private / "reads").read_text().splitlines()] == [
            ["approved", {"page": "inventory"}]]
        print(f"PASS {host} {fault}: {len(resumed)} recovered requests; 1 authorized read, 0 withheld reads, 1 Run, 1 delivery", flush=True)
    except BaseException:
        print("fault diagnostics", host, fault, rows(db, "SELECT status,last_stop_reason FROM agent_tasks"),
              rows(db, "SELECT status,iterations FROM turn_checkpoints"),
              [(boot, body[-450:]) for boot,body,_ in model.inputs[-3:]], flush=True)
        if proc and proc.returncode is not None:
            print((await proc.stderr.read()).decode()[-1500:], flush=True)
        raise
    finally:
        model.release_old.set()
        model.release_projected.set()
        await stop()
        model.close()


async def main():
    with tempfile.TemporaryDirectory(prefix="jeeves-context-") as temp:
        for host in ("standalone", "workbench"):
            for fault in ("accepted", "projected"):
                await scenario(Path(temp) / host / fault, host, fault)


if __name__ == "__main__":
    asyncio.run(main())
