"""Real main-chat handoff, workbench approval and controlled delivery through the gateway."""

import argparse
from contextlib import ExitStack
import importlib.util
import json
import os
import sqlite3
from pathlib import Path
import sys
import tempfile
import threading
from http.server import ThreadingHTTPServer

from gateway_fixture import gateway


def script(name):
    spec = importlib.util.spec_from_file_location(
        name, Path(__file__).with_name(name + ".py")
    )
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


workbench = script("smoke-workbench-document")
general = script("smoke-general-react")
GOAL = (
    "请在工作台新建一项独立任务，主聊天只负责交办。任务要求：使用配置好的 courier_submit "
    '向它的受控收件箱发送一条通知，参数 value 必须逐字为 "Quarterly count: 37."。'
    "发送前在工作台由我批准一次。交付内容是收件回执号，无需另写文件。收件由我独立核对，请把自动验收清单留空。"
    "已确认收件就汇报回执；若人工核对证实上一次未执行，重新申请审批再发送。"
)


class Fixture(general.Model):
    def answer(self, request):
        names = {t["function"]["name"] for t in request.get("tools", [])}
        if "task" in names:
            if any(m["role"] == "tool" for m in request["messages"]):
                return [general.contracts.text("已交办。")]
            return [
                general.contracts.use(
                    "handoff",
                    "task",
                    action="create",
                    items=[dict(title="受控投递", instruction=GOAL)],
                )
            ]
        return super().answer(request)


def run(root, case, live, channel):
    home = root / "home"
    home.mkdir(parents=True)
    (root / "mode").write_text(case)
    (root / "receiver.py").write_text(general.RECEIVER)
    server = dict(
        name="courier",
        command=sys.executable,
        args=[str(root / "receiver.py"), str(root)],
        manifest={"category": "other", "tools": {"submit": {"effect": "send"}}},
    )
    (home / "mcp.json").write_text(json.dumps({"servers": [server]}))
    with ExitStack() as stack:
        if live:
            model = stack.enter_context(
                ThreadingHTTPServer(("127.0.0.1", 0), workbench.Model)
            )
            model.live, model.key, model.calls, model.responses = True, live, [], []
            threading.Thread(target=model.serve_forever, daemon=True).start()
            stack.callback(model.shutdown)
            port = model.server_port
        else:
            model = Fixture(root, case, "openai")
            stack.callback(model.close)
            port = model.http.server_port
        profile = dict(
            id="test",
            model="deepseek-flash" if live else "fixture",
            provider="deepseek" if live else "ollama",
            key_source="env:JEEVES_DOCUMENT_PROXY",
            base_url=f"http://127.0.0.1:{port}",
        )
        profile["small_model"] = profile["model"]
        (home / "models.json").write_text(
            json.dumps(dict(active="test", profiles=[profile]))
        )
        (home / "settings.json").write_text(
            json.dumps(dict(graphWorkflows=False, consolidateEvery=1000))
        )
        rt = workbench.Runtime(home, None)
        stack.callback(rt.kill)
        rt.start()
        _, workspace, cookie = stack.enter_context(
            gateway(rt.base, home, workbench.web.RUNTIME_TOKEN)
        )

        def ui(action, **fields):
            return workbench.browser_action(
                workspace, cookie, channel, action, **fields
            )

        def rows(query, args=()):
            return workbench.db(home, "state.db", query, args)

        def calls():
            return len(model.calls) if live else model.request_count

        def review():
            def pending():
                cards = rt.call("/api/approval/pending?sessionId=jeeves-main")[
                    "approvals"
                ]
                return next(
                    (
                        card["request"]
                        for card in cards
                        if card["request"]["tool"] == "courier/submit"
                    ),
                    None,
                )

            req = workbench.wait_for(pending, 100)
            general.check_approval(req["tool"], req["argsPreview"])
            return req

        payload = ui("assign", goal=GOAL)
        assert payload["message"] == GOAL and payload["sessionId"] == "jeeves-main"
        req = review()
        [(task,)] = rows("SELECT task_id FROM conversation_handoffs")
        assert general.receipts(root) == []
        if case != "before":
            assert ui("approve", task=task, approval=req)["accepted"]
        if case == "approved-before":
            workbench.wait_for(lambda: (root / "awaiting-receipt").exists())
            assert general.receipts(root) == []
        if case in ("after", "lost"):
            workbench.wait_for(lambda: general.receipts(root))
        if case == "lost":
            workbench.wait_for(
                lambda: (
                    rows("SELECT status FROM agent_tasks WHERE id=?", (task,))
                    == [("needs_attention",)]
                )
            )
        if case != "normal":
            count = calls()
            for restart in range(2):
                rt.kill()
                if case == "after" and restart == 0:
                    with sqlite3.connect(home / "state.db") as db:
                        aged = db.execute(
                            "UPDATE turn_checkpoints SET updated_at=datetime('now','-2 days') WHERE turn_id=?",
                            (req["turnId"],),
                        )
                        assert aged.rowcount == 1
                rt.start()
                workbench.wait_for(
                    lambda: (
                        rows("SELECT status FROM agent_tasks WHERE id=?", (task,))
                        == [("needs_attention",)]
                    )
                )
                assert calls() == count
            assert not rt.call("/api/approval/pending?sessionId=jeeves-main")[
                "approvals"
            ]
            view = rt.call("/api/task", dict(action="operations", taskId=task))
            [op] = [r for r in view["operations"] if r["status"] == "intent"]
            assert general.receipts(root) == (
                []
                if case in ("before", "approved-before")
                else [{"value": general.BODY}]
            )
            resolution, evidence = general.reconciliation(case)
            rt.call(
                "/api/task",
                dict(
                    action="reconcile",
                    taskId=task,
                    operationId=op["id"],
                    checkpointDigest=view["checkpointDigest"],
                    resolution=resolution,
                    evidence=evidence,
                ),
            )
            (root / "mode").write_text("normal")
            rt.call("/api/task", dict(action="resume", taskId=task))
            if case in ("before", "approved-before"):
                fresh = review()
                assert fresh["requestId"] != req["requestId"]
                assert ui("approve", task=task, approval=fresh)["accepted"]
        workbench.wait_for(lambda: general.finished(home, task), 120)
        count = calls()
        rt.kill()
        rt.start()
        rt.interact(payload)
        assert calls() == count and general.receipts(root) == [{"value": general.BODY}]
        decisions = 2 if case == "approved-before" else 1
        assert rows(
            "SELECT count(*) FROM approval_log WHERE tool='courier/submit' AND outcome='approved'"
        ) == [(decisions,)]
        assert rows(
            "SELECT count(*) FROM task_completions WHERE task_id=? AND status IN ('done','produced_unverified')",
            (task,),
        ) == [(1,)]
        assert rows(
            "SELECT count(*) FROM chat_log WHERE session_id='jeeves-main' AND task_id=? AND source='task_completion'",
            (task,),
        ) == [(1,)]
        assert rows(
            "SELECT count(*) FROM task_runs WHERE task_id=? AND executor='react'",
            (task,),
        ) == [(1,)]
        if live:
            assert len(model.responses) == count and all(
                row[0] == 200 for row in model.responses
            )
        print(
            f"PASS {case} model={profile['model']} requests={count} approved={decisions} inbox=1 main_receipt=1",
            flush=True,
        )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--live", action="store_true")
    parser.add_argument("--browser", choices=["chrome", "chromium"], default="chrome")
    parser.add_argument("--output", type=Path)
    parser.add_argument(
        "cases",
        nargs="*",
        default=["normal", "before", "approved-before", "after", "lost"],
    )
    args = parser.parse_args()
    key = os.environ.pop("DEEPSEEK_API_KEY") if args.live else None
    with tempfile.TemporaryDirectory() as temporary:
        for case in args.cases:
            assert case in ("normal", "before", "approved-before", "after", "lost")
            run(
                (args.output or Path(temporary)).resolve() / case,
                case,
                key,
                args.browser,
            )
