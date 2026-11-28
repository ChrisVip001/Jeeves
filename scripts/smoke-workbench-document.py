#!/usr/bin/env python3
"""Main conversation → document Engine → workbench review and download, with real process exits."""

import argparse
from dataclasses import dataclass
from contextlib import closing, ExitStack, suppress
from gateway_fixture import gateway
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import http.client
import importlib.util
import base64
import hashlib
import json
import os
from pathlib import Path
import re
import signal
import socket
import sqlite3
import subprocess
import tempfile
import threading
import time
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location(
    "web_smoke", ROOT / "scripts/smoke-web.py"
)
web = importlib.util.module_from_spec(spec)
spec.loader.exec_module(web)
SOURCE = "盘点日期 2026-11-25；仓位 松塔；实物 37 件；差异 2 件；下次复核 12 月 3 日。"
@dataclass(frozen=True)
class DocumentCase:
    name: str
    goal: str
    proposal: str
    checks: list


MARKDOWN = DocumentCase(
    "handover.md",
    "请在工作台新建一个可独立恢复的事项，只使用上传的盘点记录，写一份简短的中文交接摘要到 handover.md。正文保留仓位、实物件数和差异。唯一的验收条件是 handover.md 文件存在。主聊天只负责交办，交付前让我在事项里审阅全文。",
    "# 盘点交接\n松塔仓位实物 37 件，差异 2 件。",
    [{"kind": "fileExists", "path": "handover.md"}],
)
INVENTORY = {"warehouse": "松塔", "units": 37, "difference": 2}
STRUCTURED = DocumentCase(
    "inventory.json",
    "请在工作台新建独立事项，仅根据上传的盘点记录生成 inventory.json；只包含 warehouse（仓位名称）、units（实物件数）和 difference（差异件数）三个字段，件数用整数。验收条件是 inventory.json 在 JSON 指针 /difference 的数值等于 2，交付前在事项里让我审阅完整文件。",
    json.dumps(INVENTORY, ensure_ascii=False),
    [{"kind": "jsonEquals", "path": "inventory.json", "pointer": "/difference", "expectedJson": "2"}],
)



def wait_for(check, timeout=90):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        result = check()
        if result:
            return result
        time.sleep(0.08)
    raise AssertionError("timed out waiting for " + check.__name__)


def db(home, name, query, args=()):
    with closing(sqlite3.connect(home / name)) as conn:
        return conn.execute(query, args).fetchall()


class Model(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        payload = self.rfile.read(int(self.headers["Content-Length"]))
        request = json.loads(payload)
        tools = {t["function"]["name"] for t in request.get("tools", [])}
        purpose = (
            "document"
            if "propose_delivery" in tools
            else ("main" if "task" in tools else "auxiliary")
        )
        if len(self.server.calls) >= 10:
            self.send_error(429, "case model request budget exhausted")
            return
        self.server.calls.append(purpose)
        if self.server.live:
            assert self.path in ("/chat/completions", "/v1/chat/completions")
            remote = http.client.HTTPSConnection("api.deepseek.com", timeout=100)
            try:
                remote.request(
                    "POST",
                    "/chat/completions",
                    body=payload,
                    headers={
                        "Authorization": "Bearer " + self.server.key,
                        "Content-Type": "application/json",
                    },
                )
                response = remote.getresponse()
                body = response.read()
                self.server.responses.append(
                    [response.status, response.getheader("x-request-id")]
                )
                self.send_response(response.status)
                self.send_header(
                    "Content-Type",
                    response.getheader("Content-Type", "application/json"),
                )
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
            finally:
                remote.close()
            return
        messages = request["messages"]
        tool_reply = messages[-1]["role"] == "tool"
        if purpose == "document" and tool_reply:
            assert messages[-1]["content"] == SOURCE
            name, arguments = (
                "propose_delivery",
                {"body": self.server.document.proposal},
            )
        elif purpose == "document":
            name, arguments = "read_source", {}
        elif purpose == "main" and not tool_reply:
            name, arguments = (
                "task",
                {
                    "action": "create",
                    "items": [
                        {
                            "title": "库存交接",
                            "instruction": self.server.document.goal,
                            "documentInputs": "uploadOnly",
                            "acceptance": self.server.document.checks,
                            **({"goal_draft": "盘点数字和字段须与来源一致"} if self.server.document is STRUCTURED else {}),
                        }
                    ],
                },
            )
        else:
            name = None
        if name:
            delta = {
                "tool_calls": [
                    {
                        "id": "call-" + name,
                        "type": "function",
                        "function": {
                            "name": name,
                            "arguments": json.dumps(arguments, ensure_ascii=False),
                        },
                    }
                ]
            }
        else:
            delta = {
                "content": "已交办。"
                if purpose == "main"
                else '{"retrieve":false,"query":"","reason":"fixture"}'
            }
        finish = "tool_calls" if name else "stop"
        usage = {"prompt_tokens": 50, "completion_tokens": 10}
        if request.get("stream"):
            if name:
                delta["tool_calls"][0]["index"] = 0
            body = (
                "data: "
                + json.dumps(
                    {"choices": [{"index": 0, "delta": delta, "finish_reason": None}]}
                )
                + "\n\ndata: "
                + json.dumps(
                    {
                        "choices": [{"index": 0, "delta": {}, "finish_reason": finish}],
                        "usage": usage,
                    }
                )
                + "\n\ndata: [DONE]\n\n"
            ).encode()
        else:
            body = json.dumps(
                {
                    "choices": [
                        {
                            "message": {"role": "assistant", **delta},
                            "finish_reason": finish,
                        }
                    ],
                    "usage": usage,
                }
            ).encode()
        self.send_response(200)
        self.send_header(
            "Content-Type",
            "text/event-stream" if request.get("stream") else "application/json",
        )
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


class Runtime:
    def __init__(self, home, document):
        self.document = document
        self.home = home
        self.process = None
        self.owner_group = None
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            self.port = s.getsockname()[1]
        self.base = f"http://127.0.0.1:{self.port}"

    def start(self):
        env = {k: v for k, v in os.environ.items() if not k.startswith("JEEVES_")}
        env.update(
            JEEVES_HOME=str(self.home),
            JEEVES_PORT=str(self.port),
            JEEVES_OPS_TOKEN=web.RUNTIME_TOKEN,
            JEEVES_WRITE="1",
            JEEVES_LLM_RETRIES="0",
            JEEVES_SEARCH_DDG="0",
            JEEVES_DOCUMENT_PROXY="local-fixture",
        )
        with (self.home / "server.log").open("a") as log:
            self.process = subprocess.Popen(
                [ROOT / "target/debug/jeeves", "runtime"],
                env=env,
                stdout=log,
                stderr=subprocess.STDOUT,
                start_new_session=True,
            )

        def ready():
            assert self.process.poll() is None, "Runtime stopped before becoming ready"
            try:
                return web.request(self.base, "/api/session/main")
            except OSError:
                return False

        wait_for(ready, 30)
        owner = int((self.home / "app-server.lock").read_text())
        parent = subprocess.check_output(
            ["ps", "-o", "ppid=", "-p", str(owner)], text=True
        )
        assert int(parent) == self.process.pid
        self.owner_group = os.getpgid(owner)
        assert self.owner_group in (owner, self.process.pid)

    def kill(self):
        if self.process is not None:
            group = self.process.pid
            groups = dict.fromkeys(
                g for g in (self.owner_group, group) if g is not None
            )
            for target in groups:
                with suppress(ProcessLookupError):
                    os.killpg(target, signal.SIGKILL)
            self.process.wait(timeout=10)
            self.process = None

            self.owner_group = None

            def group_exited():
                processes = subprocess.run(
                    ["ps", "-p", ",".join(map(str, groups)), "-o", "pid="],
                    capture_output=True,
                    text=True,
                )
                assert processes.returncode in (0, 1)
                return not processes.stdout.strip()

            wait_for(group_exited, 10)

    def call(self, path, payload=None):
        return web.request(self.base, path, payload, timeout=110)

    def assign(self):
        req = urllib.request.Request(
            self.base + "/api/upload?name=stock.txt",
            data=SOURCE.encode(),
            headers={
                "Authorization": "Bearer " + web.RUNTIME_TOKEN,
                "Content-Type": "application/octet-stream",
            },
        )
        with urllib.request.urlopen(req) as response:
            upload = json.load(response)["path"]
        self.message = {
            "sessionId": "jeeves-main",
            "messageId": "inventory-01",
            "message": f"（附件：{self.home}/{upload}）\n{self.document.goal}",
        }
        self.interact()

    def interact(self, message=None):
        req = urllib.request.Request(
            self.base + "/api/interaction",
            data=json.dumps(self.message if message is None else message).encode(),
            headers={
                "Authorization": "Bearer " + web.RUNTIME_TOKEN,
                "Content-Type": "application/json",
            },
        )
        with urllib.request.urlopen(req, timeout=150) as response:
            events = [
                json.loads(line[6:]) for line in response if line.startswith(b"data: ")
            ]
        assert not any(e.get("type") == "error" for e in events), events[-1:]
        return events

    def review(self):
        def pending():
            tasks = self.call("/api/tasks")["tasks"]
            assert len(tasks) <= 1
            if tasks and tasks[0]["status"] in (
                "needs_attention",
                "failed",
                "done",
                "cancelled",
            ):
                raise AssertionError(
                    str((tasks[0]["status"], tasks[0].get("lastStopReason")))
                )
            requests = self.call("/api/approval/pending?sessionId=jeeves-main")[
                "approvals"
            ]
            if requests:
                req = requests[0]["request"]
                assert (
                    req["tool"] == "deliver_document"
                    and req["turnId"] == tasks[0]["currentTurnId"]
                ), req["tool"]
                return tasks[0]["id"], req

        return wait_for(pending)

    def approve(self, req):
        return self.call(
            "/api/approval",
            {
                **{k: req[k] for k in ("turnId", "requestId", "version")},
                "approved": True,
                "remember": "once",
            },
        )

    def phase(self, task):
        return json.loads(
            db(
                self.home,
                "state.db",
                "SELECT checkpoint FROM workbench_documents WHERE task_id=?",
                (task,),
            )[0][0]
        )["phase"]


def browser_action(workspace, cookie, channel, action, **fields):
    params = dict(
        workspace=workspace, cookie=cookie, channel=channel, action=action, **fields
    )
    reply = subprocess.run(
        ["node", ROOT / "scripts/smoke-workbench-document.mjs"],
        input=json.dumps(params),
        text=True,
        stdout=subprocess.PIPE,
        check=True,
        timeout=210,
    )
    return json.loads(reply.stdout)


def exercise(home, model, mode, channel):
    home.mkdir(parents=True)
    profile = {
        "id": "fixture",
        "provider": "deepseek" if model.live else "ollama",
        "model": "deepseek-flash" if model.live else "fixture",
        "small_model": "deepseek-flash" if model.live else "fixture",
        "base_url": f"http://127.0.0.1:{model.server_port}",
        "key_source": "env:JEEVES_DOCUMENT_PROXY",
    }
    (home / "models.json").write_text(
        json.dumps({"active": "fixture", "profiles": [profile]})
    )
    (home / "settings.json").write_text(
        json.dumps({"consolidateEvery": 1000, "graphWorkflows": False})
    )
    model.calls.clear()
    model.responses.clear()
    document = model.document
    rt = Runtime(home, document)
    with ExitStack() as stack:
        stack.callback(rt.kill)
        rt.start()
        if channel:
            _, workspace, cookie = stack.enter_context(
                gateway(rt.base, home, web.RUNTIME_TOKEN)
            )

            def ui(action, **fields):
                return browser_action(workspace, cookie, channel, action, **fields)

            rt.message = ui("assign", source=SOURCE, goal=document.goal)
        else:
            rt.assign()
        task, approval = rt.review()
        preview = approval["argsPreview"].split("\n\n", 1)[1]
        if document is STRUCTURED:
            assert json.loads(preview) == INVENTORY, preview
        else:
            assert (
                "松塔" in preview
                and re.search(r"37\s*件", preview)
                and re.search(r"差异[^\n\d]{0,14}2\s*件", preview)
            ), preview
            assert not re.search(
                r"(?:尚未|仍未|未曾|未|待|已)(?:被)?(?:处理|核对|解决|查明|对账)|查明原因|更新记录",
                preview,
            ), preview
        if document is STRUCTURED:
            draft = db(home, "state.db", "SELECT goal_draft FROM agent_tasks WHERE id=?", (task,))[0][0]
            if draft:
                rt.call("/api/task", {"action":"confirmGoal", "taskId":task, "accept": True})
                assert not rt.approve(approval)["accepted"]
                _, revised = rt.review()
                assert draft in revised["reason"] and revised["argsPreview"] == approval["argsPreview"]
                approval = revised
        calls = list(model.calls)
        assert "main" in calls and calls.count("document") >= 2
        rt.interact()
        assert model.calls == calls
        assert not rt.approve(dict(approval, version=approval["version"] - 1))[
            "accepted"
        ]

        if mode == "missing-checkpoint":
            rt.kill()
            with closing(sqlite3.connect(home / "state.db")) as disk:
                disk.execute("DELETE FROM workbench_documents WHERE task_id=?", (task,))
                disk.commit()
            rt.start()

            def held():
                state = rt.call("/api/tasks")["tasks"][0]
                return state["status"] == "needs_attention"

            wait_for(held)
            assert db(
                home,
                "state.db",
                "SELECT status FROM task_runs WHERE task_id=?",
                (task,),
            ) == [("waiting",)]
            try:
                reply = rt.call("/api/task", dict(action="resume", taskId=task))
            except urllib.error.HTTPError as error:
                assert b"checkpoint" in error.read().lower()
            else:
                assert reply.get("code") == -32602 and "checkpoint" in reply["message"].lower(), reply
            assert held(), (
                "missing strategy checkpoint was admitted by the generic task worker"
            )
            assert db(
                home, "engine/inbox.sqlite", "SELECT count(*) FROM documents"
            ) == [(0,)]
            assert model.calls == calls
            return dict(mode=mode, requests=calls, deliveryAttempts=0)

        def allow(card):
            if mode == "chat-approval":
                rt.kill()
                rt.start()
                assert rt.review()[1]["requestId"] == card["requestId"]
                command = dict(
                    sessionId="jeeves-main",
                    messageId="after-restart-approval",
                    taskId=task,
                    message=f"approve {card['requestId']} v{card['version']}",
                )
                rt.interact(command)
                rt.interact(command)
                assert db(
                    home,
                    "state.db",
                    "SELECT outcome FROM approval_log WHERE request_id=?",
                    (card["requestId"],),
                ) == [("approved",)]
                assert rt.approve(card) == {"accepted": False, "answeredBy": "owner"}
                return
            result = (
                ui("approve", task=task, approval=card) if channel else rt.approve(card)
            )
            assert result["accepted"]

        if mode == "dependent":
            with closing(sqlite3.connect(home / "state.db")) as disk:
                disk.execute(
                    "INSERT INTO agent_tasks(id,title,session_id,status) VALUES('next','Follow up','jeeves-main','pending')"
                )
                disk.execute(
                    "INSERT INTO task_dispatch(task_id,session_id,turn_id,message) VALUES('next','next-worker','next-turn','Acknowledge the verified delivery.')"
                )
                disk.execute(
                    "INSERT INTO task_dependencies VALUES('next',?,0)", (task,)
                )
                disk.commit()
            assert db(
                home, "state.db", "SELECT count(*) FROM ready_task_dispatches"
            ) == [(0,)]
            allow(approval)
            wait_for(
                lambda: (
                    db(
                        home,
                        "state.db",
                        "SELECT status FROM agent_tasks WHERE id='next'",
                    )
                    == [("done",)]
                ),
                8,
            )
            assert db(
                home,
                "state.db",
                "SELECT executor,status FROM task_runs WHERE task_id='next'",
            ) == [("react", "completed")]
            assert db(
                home, "engine/inbox.sqlite", "SELECT count(*) FROM documents"
            ) == [(1,)]
            return dict(
                mode=mode,
                requests=list(model.calls),
                deliveryAttempts=1,
                dependentRuns=1,
            )

        if mode in ("controls", "deny", "cancel"):
            assert not model.live, "negative controls use the scripted provider"
            params = dict(
                sessionId="jeeves-main", expectedRevision=1, confirmFullAccess=False
            )
            rt.call("/api/session/permission", dict(params, mode="readOnly"))
            assert not rt.approve(approval)["accepted"]
            assert (
                rt.call("/api/approval/pending?sessionId=jeeves-main")["approvals"]
                == []
            )
            rt.call(
                "/api/session/permission",
                dict(params, mode="standard", expectedRevision=2),
            )
            _, replacement = rt.review()
            assert (
                approval["requestId"] != replacement["requestId"]
                and replacement["argsPreview"] == approval["argsPreview"]
            )
            rt.call("/api/task", dict(action="suspend", taskId=task))
            assert not rt.approve(replacement)["accepted"]
            rt.kill()
            rt.start()
            assert rt.call("/api/tasks")["tasks"][0]["status"] == "suspended"
            rt.call("/api/task", dict(action="resume", taskId=task))
            _, approval = rt.review()
            assert (
                replacement["version"] != approval["version"]
                and not rt.approve(replacement)["accepted"]
            )
            if mode in ("deny", "cancel"):
                if mode == "deny":
                    assert rt.call(
                        "/api/approval",
                        {
                            **{
                                k: approval[k]
                                for k in ("turnId", "requestId", "version")
                            },
                            "approved": False,
                            "remember": "once",
                        },
                    )["accepted"]
                else:
                    rt.call("/api/task", dict(action="cancel", taskId=task))
                wait_for(
                    lambda: rt.call("/api/tasks")["tasks"][0]["status"] == "cancelled"
                )
                rt.kill()
                rt.start()
                assert rt.call("/api/tasks")["tasks"][0]["status"] == "cancelled"
                assert db(
                    home, "engine/inbox.sqlite", "SELECT count(*) FROM documents"
                ) == [(0,)]
                assert db(
                    home, "state.db", "SELECT closed FROM workbench_documents"
                ) == [(1,)]
                assert not rt.approve(approval)["accepted"] and model.calls == calls
                return dict(mode=mode, requests=calls, deliveryAttempts=0)
        at_kill = None
        receiver = home / "engine/inbox.sqlite"
        with closing(sqlite3.connect(receiver)) as r:
            r.executescript(
                "CREATE TABLE send_attempts(id TEXT); CREATE TRIGGER count_sends BEFORE INSERT ON documents BEGIN INSERT INTO send_attempts VALUES(new.operation); END;"
            )
            if mode in ("before", "after"):
                r.execute("BEGIN IMMEDIATE")
            if mode == "settlement-fault":
                with closing(sqlite3.connect(home / "state.db")) as disk:
                    disk.execute("""CREATE TRIGGER reject_finish_event BEFORE INSERT ON task_events
                        WHEN NEW.kind='run_finished' BEGIN SELECT RAISE(ABORT,'finish event fault'); END""")
            allow(approval)
            if mode in ("before", "after"):
                wait_for(lambda: rt.phase(task) == "Dispatched", 4)
                with closing(sqlite3.connect(home / "state.db")) as j:
                    if mode == "after":
                        j.execute("BEGIN IMMEDIATE")
                        r.rollback()
                        wait_for(
                            lambda: (
                                db(
                                    home,
                                    "engine/inbox.sqlite",
                                    "SELECT COUNT(*) FROM documents",
                                )[0][0]
                                == 1
                            ),
                            4,
                        )
                    at_kill = db(
                        home, "engine/inbox.sqlite", "SELECT count(*) FROM documents"
                    )[0][0]
                    assert at_kill == (1 if mode == "after" else 0)
                    rt.kill()
                    r.rollback()
                    j.rollback()
                rt.start()
                if mode == "before":
                    _, fresh = rt.review()
                    assert (
                        fresh["version"] != approval["version"]
                        and fresh["argsPreview"] == approval["argsPreview"]
                    )
                    assert not rt.approve(approval)["accepted"]
                    allow(fresh)

        if mode == "settlement-fault":
            wait_for(lambda: rt.call("/api/tasks")["tasks"][0]["status"] in ("done", "needs_attention"))
            assert rt.call("/api/tasks")["tasks"][0]["status"] == "needs_attention"
            assert db(home, "state.db", "SELECT count(*) FROM task_completions WHERE status='done'") == [(0,)]
            assert db(home, "engine/inbox.sqlite", "SELECT count(*) FROM send_attempts") == [(1,)]
            rt.kill()
            with closing(sqlite3.connect(home / "state.db")) as disk:
                disk.execute("DROP TRIGGER reject_finish_event")
            rt.start()
            rt.call("/api/task", dict(action="resume", taskId=task))

        def complete():
            t = rt.call("/api/tasks")["tasks"][0]
            assert t["status"] not in ("needs_attention", "failed", "cancelled"), t.get(
                "lastStopReason"
            )
            return t["status"] == "done"

        wait_for(complete)
        rt.kill()
        rt.start()
        assert complete()
        artifacts = rt.call("/api/task", {"action": "artifacts", "taskId": task})
        entry = artifacts["artifacts"][0]
        data = rt.call(
            "/api/task", {"action": "file", "taskId": task, "path": entry["path"]}
        )
        received, receipt = db(
            home, "engine/inbox.sqlite", "SELECT body,receipt FROM documents"
        )[0]
        if channel:
            assert ui("read", task=task, filename=document.name, document=preview)
        assert (
            data["filename"] == document.name
            and base64.b64decode(data["data"]) == preview.encode() == received.encode()
        )
        assert db(
            home, "engine/inbox.sqlite", "SELECT count(*) FROM send_attempts"
        ) == [(1,)]
        assert db(
            home,
            "state.db",
            "SELECT count(*) FROM task_dispatch WHERE task_id=?",
            (task,),
        ) == [(0,)]
        assert db(
            home,
            "state.db",
            "SELECT count(*) FROM task_completions WHERE task_id=? AND status='done' AND verification_id IS NOT NULL",
            (task,),
        ) == [(1,)]
        if mode == "settlement-fault":
            assert db(home, "state.db", "SELECT kind FROM task_events WHERE task_id=? AND kind IN ('run_started','run_finished') ORDER BY seq", (task,)) == [("run_started",), ("run_finished",)]
        latest = artifacts["latestDelivery"]
        assert (
            latest["status"] == "done"
            and receipt in latest["summary"]
            and latest["approvalDecisions"]
        )
        assert model.calls == calls
        assert db(
            home, "state.db", "SELECT status FROM task_runs WHERE task_id=?", (task,)
        ) == [("completed",)]
        assert (
            len(
                db(
                    home,
                    "state.db",
                    "SELECT content FROM chat_log WHERE source='task_completion' AND task_id=? AND instr(content,?)>0",
                    (task, receipt),
                )
            )
            == 1
        )
        assert db(home, "engine/inbox.sqlite", "SELECT count(*) FROM documents") == [
            (1,)
        ]
        charged = db(
            home,
            "state.db",
            "SELECT count(*),sum(input_tokens+output_tokens) FROM model_requests WHERE task_id=? AND charged=1",
            (task,),
        )[0]
        assert charged[0] == calls.count("document") and charged[1] > 0
        assert db(
            home, "state.db", "SELECT spent_tokens FROM agent_tasks WHERE id=?", (task,)
        ) == [(charged[1],)]
        return dict(
            mode=mode,
            task=task,
            model=profile["model"],
            requests=calls,
            providerResponses=model.responses.copy(),
            browser=channel,
            receivedAtKill=at_kill,
            deliveryAttempts=1,
            receipt=receipt,
            sha256=hashlib.sha256(preview.encode()).hexdigest(),
            document=preview,
        )


def check_executor_upgrade():
    migrations = sorted((ROOT / "runtime/crates/jeeves-state/migrations").glob("*.sql"))
    with closing(sqlite3.connect(":memory:")) as disk:
        disk.execute("PRAGMA foreign_keys=ON")
        for migration in migrations:
            if migration.name.startswith("0039_"):
                break
            disk.executescript(migration.read_text())
        disk.execute("INSERT INTO agent_tasks(id,title,status) VALUES('old','archived','done')")
        disk.execute("INSERT INTO workbench_documents(task_id,version,revision,checkpoint,closed) VALUES('old',1,7,'{}',1)")
        disk.executemany("INSERT INTO task_runs(id,task_id,turn_id,status) VALUES(?,'old',?,?)", [
            ('document:old','document:old','completed'), ('next','document:other','running')])
        disk.executescript(migration.read_text())
        assert disk.execute("SELECT id,executor,status FROM task_runs ORDER BY id").fetchall() == [
            ("document:old","reviewed_document","completed"), ("next","react","running")]
        assert disk.execute("SELECT count(*) FROM active_document_runs").fetchone() == (0,)
        assert disk.execute("SELECT revision,closed FROM workbench_documents").fetchone() == (7,1)
        assert not disk.execute("PRAGMA foreign_key_check").fetchall()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--live",
        action="store_true",
        help="use the official DeepSeek API with DEEPSEEK_API_KEY",
    )
    parser.add_argument(
        "--browser",
        choices=["chrome", "chromium"],
        help="use the actual workbench for assignment, review and file preview",
    )
    parser.add_argument(
        "--case",
        choices=["normal", "before", "after", "controls", "deny", "cancel", "chat-approval", "missing-checkpoint", "settlement-fault", "dependent"],
        action="append",
    )
    parser.add_argument("--output", type=Path)
    parser.add_argument("--format", choices=["md", "json"], default="md")
    args = parser.parse_args()
    check_executor_upgrade()
    with (
        tempfile.TemporaryDirectory() as temp,
        ThreadingHTTPServer(("127.0.0.1", 0), Model) as model,
    ):
        root = (args.output or Path(temp)).resolve()
        model.document = STRUCTURED if args.format == "json" else MARKDOWN
        model.live, model.calls, model.responses = args.live, [], []
        model.key = os.environ.pop("DEEPSEEK_API_KEY") if args.live else None
        threading.Thread(target=model.serve_forever, daemon=True).start()
        cases = ["normal", "before", "after"]
        if not args.live and not args.browser:
            cases.extend(["chat-approval", "missing-checkpoint", "settlement-fault", "dependent", "controls", "deny", "cancel"])
        for mode in args.case or cases:
            assert not (root / mode).exists(), "Use a fresh isolated output directory"
            try:
                result = exercise(root / mode, model, mode, args.browser)
            except Exception:
                print(
                    json.dumps(
                        dict(mode=mode, requests=model.calls, responses=model.responses)
                    ),
                    flush=True,
                )
                raise
            if args.output:
                (root / mode / "result.json").write_text(
                    json.dumps(result, ensure_ascii=False, indent=2)
                )
            print(json.dumps(result, ensure_ascii=False), flush=True)


if __name__ == "__main__":
    main()
