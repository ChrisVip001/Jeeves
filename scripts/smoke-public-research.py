"""Interrupt a source-limited public research assignment on each production host."""

import argparse
import asyncio
from contextlib import ExitStack
import copy
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import importlib.util
import json
import os
from pathlib import Path
import sqlite3
import tempfile
import threading

spec = importlib.util.spec_from_file_location(
    "upgrade", Path(__file__).with_name("smoke-evidence-upgrade.py")
)
upgrade = importlib.util.module_from_spec(spec)
spec.loader.exec_module(upgrade)
general, contracts = upgrade.general, upgrade.contracts
REG = (
    Path(__file__).resolve().parents[1]
    / "runtime/crates/jeeves-research-pack/public-research.json"
)
DOMAINS = ("example.org", "example.net")


def urls(live):
    host = "https://8.8.8.8" if live else "http://93.184.216.34"
    return [f"{host}/resolve?name={domain}&type=NS" for domain in DOMAINS]


EXTRA = " Read the pages one at a time in question order. Wait for the first observation before fetching the second. For each question record one citation containing only the alphabetically FIRST NS hostname, verbatim including its trailing period, from that page's Answer array. The quote field must be the hostname alone, without JSON, surrounding punctuation or other words. After both records succeed finish immediately."
GOAL = "Which NS hostname should the register list for {}?"


def answer_names(body):
    return sorted(rr["data"] for rr in json.loads(body)["Answer"] if rr["type"] == 2)


class Fixture(contracts.Fixture):
    def answer(self, req):
        messages = req["messages"]
        ids = {m.get("tool_call_id") for m in messages}
        pages = urls(False)
        if "read1" not in ids:
            return [contracts.use("read1", "fetch_url", url=pages[0])]
        if "outside" not in ids:
            return [
                contracts.use(
                    "outside", "fetch_url", url="http://93.184.216.34/private"
                )
            ]
        if "read2" not in ids:
            return [contracts.use("read2", "fetch_url", url=pages[1])]
        for i in (1, 2):
            if f"record{i}" not in ids:
                quote = (
                    f"a{i}.example." if self.case != "forged" else "not-in-the-page."
                )
                if self.case == "oversize":
                    quote = next(
                        m["content"].split("external data.\n")[-1]
                        for m in messages
                        if m.get("tool_call_id") == f"read{i}"
                    )
                return [
                    contracts.use(
                        f"record{i}",
                        "research_evidence",
                        action="record",
                        question=i,
                        citations=[dict(source=i, quote=quote)],
                    )
                ]
        if self.case == "late-withdrawal":
            self.withdraw()
        return [contracts.text("UNVERIFIED MODEL DRAFT")]


class Pages(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        self.server.reads.append(self.path)
        if self.server.fault == "redirect" and self.path == urls(False)[1]:
            self.send_response(302)
            self.send_header("Location", "http://93.184.216.34/private")
            self.end_headers()
            return
        i = urls(False).index(self.path) + 1 if self.path in urls(False) else 0
        body = json.dumps(
            {
                "Answer": [
                    {"type": 2, "data": f"z{i}.example."},
                    {"type": 2, "data": f"a{i}.example."},
                ]
            }
        ).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


async def exercise(root, host, fault, key):
    home, work = root / "home", root / "work"
    reg = home / "capability-packs/public-research.json"
    reg.parent.mkdir(parents=True)
    work.mkdir()
    db = home / ("state.db" if host == "workbench" else "engine/general/state.db")
    catalog = json.loads(REG.read_text())
    catalog["releases"]["1"]["rules"] += EXTRA
    catalog["releases"]["1"]["maxQuoteChars"] = 48
    reg.write_text(json.dumps(catalog))
    pages = urls(bool(key))
    goal = "/deep_research\n" + "\n".join(
        ["only source " + url for url in pages] + [GOAL.format(d) for d in DOMAINS]
    )

    def rows(sql, *args):
        with sqlite3.connect(db) as c:
            return c.execute(sql, args).fetchall()

    def read_state():
        return json.loads(rows("SELECT state_json FROM research_evidence")[0][0])

    with ExitStack() as stack:
        gate, model, env = stack.enter_context(
            upgrade.model_gate(home, root, fault, key, Fixture, "Observation #1;")
        )
        if fault == "late-withdrawal":

            def withdraw():
                changed = json.loads(reg.read_text())
                changed["releases"].pop("1", None)
                reg.write_text(json.dumps(changed))

            gate.fixture.withdraw = withdraw
        if not key:
            web = stack.enter_context(ThreadingHTTPServer(("127.0.0.1", 0), Pages))
            web.fault = fault
            web.reads = []
            threading.Thread(target=web.serve_forever, daemon=True).start()
            stack.callback(web.shutdown)
            env.update(
                http_proxy=f"http://127.0.0.1:{web.server_port}",
                no_proxy="127.0.0.1,localhost",
            )
        env.update(
            JEEVES_PLAN="0",
            JEEVES_CONTEXT_WINDOW="64000",
            JEEVES_COMPACT_THRESHOLD="0.8",
        )
        app = proc = None
        task = "public-dns"

        async def boot(first=False):
            nonlocal app, proc, task
            if host == "workbench":
                app = await general.recovery.App.start(
                    contracts.BINARY, home, work, approval="on-request", extra_env=env
                )
                if first:
                    await app.request(
                        "interaction/start",
                        dict(sessionId="jeeves-main", messageId="assign", message=goal),
                    )
                    await general.recovery.wait_for(
                        lambda: rows("select id from agent_tasks"), "admitted research"
                    )
                    [(task,)] = rows("select id from agent_tasks")
            else:
                if first:
                    await general.result(
                        await general.engine(home, env, "start", task, "test", goal)
                    )
                proc = await general.engine(home, env, "drive", task)

        async def stop():
            nonlocal app, proc
            if app:
                await app.kill()
                app = None
            if proc:
                await general.kill(proc)
                proc = None

        async def status(expected):
            if app:
                await general.recovery.status(app, task, expected)
            else:
                state = await general.result(proc)
                assert state["status"] == expected, (
                    state["status"],
                    state["reason"],
                    state["operations"][-2:],
                )

        try:
            await boot(True)
            assert await asyncio.to_thread(gate.paused.wait, 85), (
                "first observation",
                gate.statuses,
                rows("select status,last_stop_reason from agent_tasks"),
            )
            [(run, turn)] = rows("select id,turn_id from task_runs")
            assert [o["url"] for o in read_state()["observations"]] == pages[:1]
            await stop()
            gate.release.set()
            split = len(gate.requests)
            updated = copy.deepcopy(catalog)
            updated["active"] = "2"
            updated["releases"]["2"] = {
                "rules": catalog["releases"]["1"]["rules"].replace(
                    "alphabetically FIRST", "alphabetically LAST"
                ),
                "sources": {},
            }
            if fault == "retired":
                del updated["releases"]["1"]
            if fault == "tampered":
                updated["releases"]["1"]["rules"] += " changed"
            reg.write_text(json.dumps(updated))
            if fault == "missing":
                with sqlite3.connect(db) as conn:
                    conn.execute("update agent_tasks set evidence_bindings=NULL")
            if fault == "grant":
                with sqlite3.connect(db) as conn:
                    conn.execute("update agent_tasks set evidence_reads='{}'")
            if fault in ("both-missing", "snapshot"):
                with sqlite3.connect(db) as conn:
                    if fault == "both-missing":
                        conn.execute(
                            "UPDATE agent_tasks SET evidence_bindings=NULL,evidence_reads=NULL"
                        )
                    else:
                        conn.execute(
                            "UPDATE research_run_evidence SET state_json=json_set(state_json,'$.observations[0].text','substituted')"
                        )
            await boot()
            if fault in (
                "retired",
                "missing",
                "grant",
                "tampered",
                "both-missing",
                "snapshot",
            ):
                for n in range(2):
                    if n:
                        await boot()
                    await status("needs_attention")
                    await stop()
                assert gate.statuses and set(gate.statuses) == {200}
                assert len(gate.requests) == split
                assert [o["url"] for o in read_state()["observations"]] == pages[:1]
                assert not rows("select 1 from task_completions where status='done'")
                assert rows("select id,turn_id from task_runs") == [(run, turn)]
                if not key:
                    assert web.reads == pages[:1], web.reads
                print(
                    f"PASS {host} {fault} {model} HTTP_200={len(gate.statuses)}; same Run held; post-restart requests/reads/deliveries=0",
                    flush=True,
                )
                return
            for req in gate.requests[split:]:
                assert "alphabetically LAST" not in str(req["messages"])
            if fault in ("redirect", "forged", "oversize", "late-withdrawal"):
                await status("needs_attention")
                assert not rows("select 1 from task_completions where status='done'")
                assert web.reads == pages, web.reads
                print(
                    f"PASS {host} {fault}: no final receipt; GETs={web.reads}",
                    flush=True,
                )
                return
            await status("done")
            state = read_state()
            [(rid, summary)] = rows(
                "select run_id,summary from task_completions where status='done'"
            )
            assert rid == run and "UNVERIFIED MODEL DRAFT" not in summary
            assert len(state["observations"]) == len(state["bindings"]) == 2
            assert rows(
                "SELECT count(*) FROM tool_operations WHERE run_id=? AND tool='fetch_url' AND status='succeeded' AND output_preview LIKE 'Observation #%'",
                run,
            ) == [(2,)]
            quotes = []
            for i, (o, binding, url) in enumerate(
                zip(state["observations"], state["bindings"], pages)
            ):
                receipt = o["receipt"]["Page"]
                body = o["text"]
                assert receipt == dict(requested=url, effective=url, complete=True), (
                    receipt
                )
                assert hashlib.sha256(body.encode()).hexdigest() == o["digest"], o
                expected = answer_names(body)[0]
                assert binding["citations"] == [dict(source=i + 1, quote=expected)], (
                    binding,
                    expected,
                    body,
                )
                assert f"> {expected}\n\n<{url}>" in summary, summary
                quotes.append(expected)
            assert gate.requests[split:] and all(
                "alphabetically FIRST" in str(req["messages"])
                and "alphabetically LAST" not in str(req["messages"])
                for req in gate.requests[split:]
                if req.get("tools")
            )
            assert set(gate.statuses) == {200}
            before = len(gate.requests)
            await stop()
            await boot()
            await status("done")
            assert rows("select id,turn_id from task_runs") == [(run, turn)] and rows(
                "select count(*) from task_completions where status='done'"
            ) == [(1,)]
            assert before == len(gate.requests)
            if not key:
                assert web.reads == pages, web.reads
            print(
                f"PASS {host} {fault} {model} HTTP_200={len(gate.statuses)}; pages={pages}; verified quotes={quotes}; one Run/Turn/receipt",
                flush=True,
            )
        except Exception:
            print(
                "DIAGNOSTICS",
                host,
                fault,
                gate.statuses,
                rows("select status,last_stop_reason from agent_tasks")
                if db.exists()
                else [],
                flush=True,
            )
            if app and hasattr(app, "log"):
                print(Path(app.log.name).read_text()[-1200:], flush=True)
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
    with tempfile.TemporaryDirectory(prefix="jeeves-public-") as d:
        for host in ("standalone", "workbench"):
            for fault in (
                ("upgrade", "retired")
                if key
                else (
                    "upgrade",
                    "retired",
                    "tampered",
                    "missing",
                    "grant",
                    "forged",
                    "oversize",
                    "late-withdrawal",
                    "both-missing",
                    "snapshot",
                    "redirect",
                )
            ):
                await exercise(Path(d) / host / fault, host, fault, key)


if __name__ == "__main__":
    asyncio.run(main())
