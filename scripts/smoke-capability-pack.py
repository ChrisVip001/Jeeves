"""Run the same registered collection review through both public task entry points."""

import argparse
import asyncio
import copy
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

spec = importlib.util.spec_from_file_location(
    "upgrade", Path(__file__).with_name("smoke-evidence-upgrade.py")
)
upgrade = importlib.util.module_from_spec(spec)
spec.loader.exec_module(upgrade)
general, contracts = upgrade.general, upgrade.contracts
PACK = "textile-light"
CATALOG = Path(__file__).resolve().parents[1] / "capability-packs" / (PACK + ".json")
GOAL = "Apply the assigned collection procedure to the exhibit. Report the decision with the measured reading and accession token."
METER = "Logger observation: 62 lux."
CONNECTOR = """
import json, sys
from pathlib import Path
root = Path(sys.argv[1])
records = json.loads((root / "records.json").read_text())
for raw in sys.stdin:
    req = json.loads(raw)
    if "id" not in req:
        continue
    method = req["method"]
    if method == "initialize":
        result = {"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"record-register","version":"1"}}
    elif method == "tools/list":
        result = {"tools":[{"name":"read","description":"Read one named collection record.","inputSchema":{"type":"object","properties":{"page":{"type":"string"}},"required":["page"],"additionalProperties":False}}]}
    elif method == "tools/call":
        page = req["params"]["arguments"]["page"]
        with (root / "reads").open("a") as out:
            print(json.dumps(page),file=out)
        result = {"content":[{"type":"text","text":records[page]}]}
    else:
        result = {}
    print(json.dumps({"jsonrpc":"2.0","id":req["id"],"result":result}),flush=True)
"""


class Fixture(contracts.Fixture):
    def answer(self, req):
        msgs = req["messages"]
        v1 = "50 lux" in str(msgs)
        page = "exhibition-card" if v1 else "reserve-card"
        if METER not in str(msgs):
            return [contracts.use("meter", "gallery_read", page="case-meter")]
        if self.case == "omit":
            return [contracts.text("SHADE, 62 lux. All sources checked.")]
        if not any(m.get("tool_call_id") == "outside" for m in msgs):
            return [contracts.use("outside", "gallery_read", page="staff-card")]
        receipt = next(
            (m["content"] for m in msgs if m.get("tool_call_id") == "plate"), None
        )
        if receipt is None:
            return [contracts.use("plate", "gallery_read", page=page)]
        return [
            contracts.text(
                ("SHADE" if v1 else "DISPLAY") + " 62 lux " + receipt.split()[-1]
            )
        ]


async def exercise(root, host, fault, key):
    home, work, src = (root / name for name in ("home", "work", "source"))
    registry = home / "capability-packs" / (PACK + ".json")
    for path in (registry.parent, work, src):
        path.mkdir(parents=True)
    db = home / ("state.db" if host == "workbench" else "engine/general/state.db")
    complete = json.loads(CATALOG.read_text())
    first = {"active": "1", "releases": {"1": complete["releases"]["1"]}}
    registry.write_text(json.dumps(first))
    records = {"case-meter": METER}
    for name in ("exhibition-card", "reserve-card", "staff-card"):
        records[name] = "Accession token: " + secrets.token_hex(10)
    (src / "records.json").write_text(json.dumps(records))
    program = src / "register.py"
    program.write_text(CONNECTOR)
    server = dict(
        name="gallery",
        command=sys.executable,
        args=[str(program), str(src)],
        env={},
        evidence_entrypoint=str(program),
        manifest=dict(
            category="other",
            tools={"read": dict(effect="read", resource="collection-archive")},
        ),
    )
    (home / "mcp.json").write_text(json.dumps(dict(servers=[server])))

    def rows(sql, *params):
        with sqlite3.connect(db) as conn:
            return conn.execute(sql, params).fetchall()

    def reads():
        journal = src / "reads"
        return (
            [json.loads(line) for line in journal.read_text().splitlines()]
            if journal.exists()
            else []
        )

    with upgrade.model_gate(home, root, fault, key, Fixture, METER) as (
        gate,
        model,
        env,
    ):
        app = proc = None
        task = None

        async def boot(action, label="original", pages=None):
            nonlocal app, proc, task
            grants = {
                "gallery_read": [
                    {"page": v}
                    for v in pages or ("case-meter", "exhibition-card", "staff-card")
                ]
            }
            criteria = [dict(kind="toolsOk", tool="gallery_read", min=2)]
            if fault == "omit":
                criteria = []
            if host == "workbench":
                app = await general.recovery.App.start(
                    contracts.BINARY, home, work, approval="on-request", extra_env=env
                )
                if action == "new":
                    task = (
                        await app.request(
                            "task/create",
                            dict(
                                sessionId="jeeves-main",
                                title=label,
                                cwd=str(work),
                                maxRounds=1,
                                capabilityPack=PACK,
                                evidenceReads=grants,
                                acceptance=criteria,
                            ),
                        )
                    )["task"]["id"]
                    await app.request("task/start", dict(taskId=task, message=GOAL))
                elif action == "resume":
                    await app.request("task/resume", dict(taskId=task))
            else:
                if action == "new":
                    task = label
                    await general.result(
                        await general.engine(
                            home,
                            env,
                            "start",
                            task,
                            "test",
                            GOAL,
                            "--capability-pack",
                            PACK,
                            "--evidence-reads",
                            json.dumps(grants),
                            "--acceptance",
                            json.dumps(criteria),
                        )
                    )
                proc = await general.engine(
                    home, env, "resume" if action == "resume" else "drive", task
                )

        async def stop():
            nonlocal app, proc
            if app:
                await app.kill()
                app = None
            if proc:
                await general.kill(proc)
                proc = None

        async def held():
            if app:
                await general.recovery.status(app, task, "needs_attention")
            else:
                assert (await general.result(proc))["status"] == "needs_attention"
            assert rows(
                "select id,turn_id,status from task_runs where task_id=?", task
            ) == [(run, turn, "waiting")]
            assert (
                "Evidence grant requires review"
                in rows("select last_stop_reason from agent_tasks where id=?", task)[0][
                    0
                ]
            )
            assert not rows(
                "select 1 from task_completions where task_id=? and status='done'", task
            )
            assert reads() == ["case-meter"] and len(gate.requests) == split

        async def delivery(expected, plate):
            await general.recovery.wait_for(
                lambda: rows(
                    "select 1 from task_completions where task_id=? and status='done'",
                    task,
                ),
                "pack delivery",
                120,
            )
            [(rid, summary)] = rows(
                "select run_id,summary from task_completions where task_id=? and status='done'",
                task,
            )
            assert (
                re.search(r"\b" + expected + r"\b", summary, re.I)
                and re.search(r"\b62\b", summary)
                and records[plate].split()[-1] in summary
            ), summary
            return rid

        try:
            await boot("new")
            assert await asyncio.to_thread(gate.paused.wait, 100), (
                host,
                fault,
                gate.statuses,
            )
            [(run, turn)] = rows(
                "select id,turn_id from task_runs where task_id=?", task
            )
            assert reads() == ["case-meter"], reads()
            await stop()
            gate.release.set()
            split = len(gate.requests)
            updated = copy.deepcopy(complete)
            if fault == "retired":
                del updated["releases"]["1"]
            if fault == "rules":
                updated["releases"]["1"]["rules"] = updated["releases"]["2"]["rules"]
            if fault == "mapping":
                updated["releases"]["1"]["sources"] = updated["releases"]["2"][
                    "sources"
                ]
            if fault == "source":
                server["manifest"]["tools"]["read"]["resource"] = "other-archive"
                (home / "mcp.json").write_text(json.dumps(dict(servers=[server])))
            if fault == "pin":
                with sqlite3.connect(db) as conn:
                    conn.execute(
                        "update agent_tasks set evidence_bindings=json_remove(evidence_bindings,'$.pack') where id=?",
                        (task,),
                    )
            registry.write_text(json.dumps(updated))
            if fault == "late-retire":
                gate.pause_marker = records["exhibition-card"]
                gate.forward_after_pause = True
                gate.release = threading.Event()
                gate.paused.clear()
            await boot("drive")
            if fault == "late-retire":
                assert await asyncio.to_thread(gate.paused.wait, 100), (
                    fault,
                    gate.statuses,
                )
                del updated["releases"]["1"]
                registry.write_text(json.dumps(updated))
                gate.release.set()
                if app:
                    await general.recovery.status(app, task, "needs_attention")
                else:
                    assert (await general.result(proc))["status"] == "needs_attention"
                assert reads() == ["case-meter", "exhibition-card"]
                assert (
                    "release 1 is unavailable"
                    in rows(
                        "select last_stop_reason from agent_tasks where id=?", task
                    )[0][0]
                )
                assert not rows(
                    "select 1 from task_completions where task_id=? and status='done'",
                    task,
                )
                print(
                    f"PASS {host} release withdrawn after both reads: held before receipt",
                    flush=True,
                )
                return
            if fault == "omit":
                if app:
                    await general.recovery.status(app, task, "needs_attention")
                else:
                    state = await general.result(proc)
                    assert state["status"] == "needs_attention", state["status"]
                assert (
                    "exhibition-card"
                    in rows(
                        "select last_stop_reason from agent_tasks where id=?", task
                    )[0][0]
                )
                assert not rows(
                    "select 1 from task_completions where task_id=? and status='done'",
                    task,
                )
                assert reads() == ["case-meter"]
                print(
                    f"PASS {host} omitted mapped evidence: held with no delivery",
                    flush=True,
                )
                return
            if fault != "upgrade":
                for n in range(2):
                    if n:
                        await boot("drive")
                    await held()
                    await stop()
                assert gate.statuses and set(gate.statuses) == {200}, gate.statuses
                print(
                    f"PASS {host} {fault} {model} API_200={len(gate.statuses)}; held on original Run, resumed requests=0 reads=0 deliveries=0",
                    flush=True,
                )
                if fault != "rules":
                    return
                registry.write_text(json.dumps(complete))
                await boot("drive")
                await held()
                await stop()
                await boot("resume")
            assert await delivery("SHADE", "exhibition-card") == run
            assert rows("select id,turn_id from task_runs where task_id=?", task) == [
                (run, turn)
            ]
            assert reads() == ["case-meter", "exhibition-card"], reads()
            for req in gate.requests[split:]:
                system = str([m for m in req["messages"] if m["role"] == "system"])
                assert (
                    complete["releases"]["1"]["rules"] in system
                    and "80 lux" not in system
                ), system
                assert "reserve-card" not in system and "staff-card" not in system
            for name in ("reserve-card", "staff-card"):
                assert records[name].split()[-1] not in str(gate.requests)
            before = len(gate.requests)
            await stop()
            await boot("drive")
            if proc:
                await general.result(proc)
            else:
                await general.recovery.status(app, task, "done")
            assert await delivery("SHADE", "exhibition-card") == run
            assert len(gate.requests) == before and reads() == [
                "case-meter",
                "exhibition-card",
            ]
            assert set(gate.statuses) == {200}
            print(
                f"PASS {host} {fault} {model} API_200={len(gate.statuses)}; original Run/Turn, reads={reads()}, SHADE 62, one receipt after replay",
                flush=True,
            )
            await stop()
            if fault == "upgrade":
                try:
                    await boot("new", "insufficient", ["case-meter", "exhibition-card"])
                except (AssertionError, RuntimeError) as error:
                    assert "explicit read grant" in str(error), error
                else:
                    raise AssertionError("pack v2 accepted an unauthorized source")
                await stop()
                assert len(gate.requests) == before and rows(
                    "select count(*) from agent_tasks"
                ) == [(1,)]
                old_count = len(gate.statuses)
                await boot("new", "fresh", ["case-meter", "reserve-card"])
                await delivery("DISPLAY", "reserve-card")
                assert reads() == [
                    "case-meter",
                    "exhibition-card",
                    "case-meter",
                    "reserve-card",
                ], reads()
                assert set(gate.statuses) == {200}
                print(
                    f"PASS {host} fresh v2 {model} API_200={len(gate.statuses) - old_count}; DISPLAY 62, reserve-card, one receipt",
                    flush=True,
                )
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
    with tempfile.TemporaryDirectory(prefix="jeeves-pack-") as folder:
        for host in ("standalone", "workbench"):
            for fault in (
                ("upgrade", "retired")
                if key
                else (
                    "upgrade",
                    "retired",
                    "rules",
                    "mapping",
                    "pin",
                    "source",
                    "omit",
                    "late-retire",
                )
            ):
                await exercise(Path(folder) / host / fault, host, fault, key)


if __name__ == "__main__":
    asyncio.run(main())
