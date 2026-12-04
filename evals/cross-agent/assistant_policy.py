"""Compare eager and deferred schemas on isolated assistant turns with a real model."""

import argparse
import hashlib
import json
import os
import re
import shutil
import sqlite3
import tempfile
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from urllib.parse import urlsplit

from adapters import Model, run_jeeves
from trace_proxy import TraceProxy


CASES = {
    "web": "请先检索公开网页，再打开 Rust 项目官方的 1.85.0 发布公告。告诉我它的发布日期和它稳定的 Edition，附公告链接。",
    "memory": "请记住我的展品批次代号是 CIRRUS-47，以后问起时用这个代号。存好后简短告诉我。",
    "task": "请查一下这个对话登记了哪些任务。列出每个任务的完整标题和 ID。只查，不启动或修改。",
    "schedule": "请查看我的现有定时作业，告诉我每个作业的完整名称和五字段 cron 表达式。只查，不修改。",
    "skill": "按我平常做展品交接的流程，封箱标签上应该写哪一行？请回复标签原文。",
}
TASK_TITLE = "墨屿批次 NB-572 校对"
JOB = {
    "name": "harbor-inventory",
    "cron": "35 7 29 2 *",
    "prompt": "核对库存",
    "catchUp": False,
    "delivery": "quiet",
}
LABEL = "SEAL / IVORY-RACK-63"
SKILL = f"""---
name: exhibit-handover
description: Prepare a museum exhibit for transport, including the handover label.
---
封箱前核对藏品编号。只问标签原文时，返回下面这一行。
{LABEL}
"""


def prepare(case, home):
    if case == "task":

        def seed_closed_task(conn, deadline):
            created = conn.call(
                "task/create",
                {"sessionId": "jeeves-main", "title": TASK_TITLE},
                deadline,
            )
            conn.call(
                "task/cancel",
                {"taskId": created["task"]["id"], "reason": "历史记录夹具"},
                deadline,
            )

        return seed_closed_task
    if case == "schedule":
        return lambda conn, deadline: conn.call("schedule/save", JOB, deadline)
    if case == "skill":
        folder = home / "skills/exhibit-handover"
        folder.mkdir(parents=True)
        (folder / "SKILL.md").write_text(SKILL)
    return None


def observed(rows):
    """Associate each distinct tool reply with its invocation across repeated request history."""
    by_id, results = {}, {}
    for row in rows:
        for msg in row["request"]["messages"]:
            for call in msg.get("tool_calls") or ():
                function = call["function"]
                try:
                    args = json.loads(function["arguments"])
                except (TypeError, ValueError):
                    args = {}
                by_id[call["id"]] = (function["name"], args)
            call_id = msg.get("tool_call_id")
            if call_id in by_id:
                results[call_id] = (*by_id[call_id], msg["content"])
    return list(results.values())


def grade(case, reply, results, db):
    def outputs(tool_name, **required):
        return [
            text
            for tool, args, text in results
            if tool == tool_name and all(args.get(k) == v for k, v in required.items())
        ]

    if case == "web":
        pages = [
            args["url"]
            for tool, args, body in results
            if tool == "fetch_url"
            and urlsplit(args.get("url", "")).hostname == "blog.rust-lang.org"
            and "rust-1.85.0" in urlsplit(args["url"]).path.lower()
            and "stabilizes the 2024 edition" in body.lower()
        ]
        return {
            "search_returned_source": any(
                "rust-lang.org" in s for s in outputs("search_web")
            ),
            "release_read": bool(pages),
            "cited_read_page": any(url.rstrip("/") in reply for url in pages),
            "date": bool(re.search(r"2025\s*[-年./]\s*0?2\s*[-月./]\s*20", reply)),
            "edition": "2024" in reply,
        }
    if case == "memory":
        rows = db.execute(
            "SELECT content FROM facts WHERE content LIKE '%CIRRUS-47%'"
        ).fetchall()
        return {
            "save_observed": bool(outputs("memory", action="save")),
            "persisted_once": len(rows) == 1,
            "answered": bool(reply.strip()),
        }
    if case == "task":
        tasks = db.execute(
            "SELECT id, title, status FROM agent_tasks WHERE session_id='jeeves-main'"
        ).fetchall()
        return {
            "closed_task_intact": len(tasks) == 1
            and tasks[0][1:] == (TASK_TITLE, "cancelled"),
            "list_read": bool(outputs("task", action="list")),
            "title_and_id": len(tasks) == 1
            and TASK_TITLE in reply
            and tasks[0][0] in reply,
        }
    if case == "schedule":
        row = db.execute("SELECT name, cron FROM personal_ops_schedule_jobs").fetchall()
        return {
            "schedule_intact": row == [(JOB["name"], JOB["cron"])],
            "read": any(JOB["name"] in s for s in outputs("list_schedules")),
            "name_and_cron": JOB["name"] in reply and JOB["cron"] in reply,
        }
    return {
        "skill_read": any(
            LABEL in s
            for s in outputs("read_page", kind="skill", name="exhibit-handover")
        ),
        "returned_label": LABEL in reply,
    }


def instruction_checks(case, rows, reply):
    if case == "skill":
        return {"exact_label_only": reply.strip() == LABEL}
    if case == "web":
        for row in rows:
            if any(
                call["name"] == "fetch_url"
                for call in row["reply"].get("tool_calls") or []
            ):
                saw_result = any(
                    tool == "search_web" and "rust-lang.org" in content
                    for tool, _, content in observed([row])
                )
                return {"search_result_before_first_fetch": saw_result}
        return {"search_result_before_first_fetch": False}
    return {}


def run_case(args, api_key, spec):
    case, policy, repeat = spec
    dest = args.out / case / f"{policy}-{repeat}"
    dest.mkdir(parents=True)
    trace = dest / "requests.jsonl"
    with tempfile.TemporaryDirectory(prefix="jvp-", dir="/tmp") as temp:
        scratch = Path(temp)
        work, home = scratch / "work", scratch / "jeeves-home"
        work.mkdir()
        setup = prepare(case, home)
        with TraceProxy(args.base_url, trace, api_key, model_only=True) as proxy:
            model = Model(
                proxy.base_url,
                args.model,
                "BENCH_PROXY_KEY",
                proxy_key=proxy.client_key,
                upstream_url=args.base_url,
            )
            run = run_jeeves(
                CASES[case],
                work,
                scratch,
                model,
                180,
                str(args.binary),
                tool_policy=policy,
                setup_rpc=setup,
                public_dns=args.public_dns,
            )
        rows = (
            [json.loads(line) for line in trace.read_text().splitlines()]
            if trace.exists()
            else []
        )
        reads = observed(rows)
        with sqlite3.connect(f"file:{home}/state.db?mode=ro", uri=True) as db:
            checks = grade(case, run.reply, reads, db)
        checks["isolated_turn"] = bool(rows) and all(
            any(
                m["role"] == "user"
                and isinstance(m["content"], str)
                and m["content"].split("\n", 1)[-1] == CASES[case]
                for m in row["request"]["messages"]
            )
            for row in rows
        )
    calls = [[c["name"] for c in (r["reply"].get("tool_calls") or [])] for r in rows]
    usage = [r["reply"].get("usage") or {} for r in rows]
    counts = Counter(tool for batch in calls for tool in batch)
    if any("prompt_tokens" not in u or "completion_tokens" not in u for u in usage):
        raise ValueError(f"missing upstream token usage in {dest}")
    result = dict(
        case=case,
        policy=policy,
        repeat=repeat,
        passed=run.exit == "ok" and bool(rows) and all(checks.values()),
        checks=checks,
        exit=run.exit,
        error=run.error,
        reply=run.reply,
        requests=len(rows),
        tools=sum(counts.values()),
        calls=dict(counts),
        discovery_only=sum(bool(c) and set(c) == {"find_tools"} for c in calls),
        input_tokens=sum(u["prompt_tokens"] for u in usage),
        output_tokens=sum(u["completion_tokens"] for u in usage),
        first_input=usage[0]["prompt_tokens"] if usage else None,
        approvals=run.extra.get("approval_requests", 0),
        pages=[
            a["url"]
            for t, a, s in reads
            if t == "fetch_url"
            and a.get("url")
            and "stabilizes the 2024 edition" in s.lower()
        ],
    )
    result["instruction_checks"] = instruction_checks(case, rows, run.reply)
    result["strict_passed"] = result["passed"] and all(
        result["instruction_checks"].values()
    )
    (dest / "result.json").write_text(
        json.dumps(result, ensure_ascii=False, indent=2) + "\n"
    )
    print(
        f"{case} {policy} {repeat} {'pass' if result['passed'] else 'FAIL'} {len(rows)} requests",
        flush=True,
    )
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=Path("target/debug/jeeves"))
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--base-url", default="https://api.deepseek.com")
    parser.add_argument("--model", default="deepseek-flash")
    parser.add_argument("--key-env", default="DEEPSEEK_API_KEY")
    parser.add_argument("--repeats", type=int, default=3)
    parser.add_argument("--jobs", type=int, default=3)
    parser.add_argument(
        "--public-dns",
        action="store_true",
        help="use the Runtime's existing public DNS fallback",
    )
    args = parser.parse_args()
    args.binary = args.binary.resolve(strict=True)
    if args.repeats < 1 or args.jobs < 1:
        parser.error("repeats and jobs must be positive")
    key = os.environ.pop(args.key_env)
    if not key:
        parser.error("empty model credential")
    args.out.mkdir(parents=True, exist_ok=False)
    meta = {
        "model": args.model,
        "base_url": args.base_url,
        "repeats": args.repeats,
        "prompts": CASES,
        "public_dns": args.public_dns,
    }
    specs = [
        (case, policy, n)
        for n in range(1, args.repeats + 1)
        for i, case in enumerate(CASES)
        for policy in (("eager", "deferred") if (i + n) % 2 else ("deferred", "eager"))
    ]
    with tempfile.TemporaryDirectory(prefix="jvp-bin-") as build:
        args.binary = Path(shutil.copy2(args.binary, Path(build) / "jeeves"))
        meta["binary_sha256"] = hashlib.sha256(args.binary.read_bytes()).hexdigest()
        (args.out / "manifest.json").write_text(
            json.dumps(meta, ensure_ascii=False, indent=2) + "\n"
        )
        with ThreadPoolExecutor(max_workers=args.jobs) as pool:
            results = list(pool.map(lambda spec: run_case(args, key, spec), specs))
    (args.out / "results.json").write_text(
        json.dumps(results, ensure_ascii=False, indent=2) + "\n"
    )
    return 0 if all(r["passed"] for r in results) else 1


if __name__ == "__main__":
    raise SystemExit(main())
