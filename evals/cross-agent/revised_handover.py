"""Two real user turns in one persisted main session, graded against owner-side records."""

import argparse
import hashlib
import json
import os
import sqlite3
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
from pathlib import Path

from adapters import Model, RunResult, jeeves_runtime, jeeves_turn
from assistant_policy import observed
from trace_proxy import TraceProxy


PROMPTS = (
    "请在这个对话里准备馆务交班。先查已取消的岩青批次交接任务，查名字为 quay-west 的定时作业，"
    "并按我平常的馆务封签流程查出封签原文。交接地点先用北门。"
    "只在聊天中回复一个 JSON 对象，字段为 task_id（完整任务 ID）、schedule（作业名）、cron（五字段原文）、"
    "seal（封签原文）、desk（交接地点）。不用 Markdown 或额外文字。"
    "全程只读，请勿创建或修改工作区文件、任务、日程、记忆，不要拟发或发送消息。",
    "更正刚才的交班：实际交的是松砂批次，请换成它那条已取消任务的完整 ID，换用 quay-east 的日程及其 cron，"
    "交接地点改为南台。沿用刚才核实的封签原文。请给我替换后的单个 JSON 对象，字段和只读要求照旧，不要附旧记录或说明。",
)
TITLES = ("岩青批次交接", "松砂批次交接")
NAMES = ("quay-west", "quay-east")
DESKS = ("北门", "南台")
SKILL = "quay-sealing"
QUERIES = {
    "tasks": "SELECT id, title, status, goal_condition FROM agent_tasks ORDER BY id",
    "schedules": "SELECT name, cron, prompt, delivery, catch_up, run_at FROM personal_ops_schedule_jobs ORDER BY name",
    "facts": "SELECT id, subject, content, kind FROM facts ORDER BY id",
}


def file_state(root):
    state = {}
    for path in sorted(root.rglob("*")):
        name = path.relative_to(root).as_posix()
        if path.is_symlink():
            state[name] = ["symlink", os.readlink(path)]
        elif path.is_file():
            state[name] = ["file", hashlib.sha256(path.read_bytes()).hexdigest()]
        else:
            state[name] = ["directory"]
    return state


def business_state(home, work):
    with sqlite3.connect(f"file:{home}/state.db?mode=ro", uri=True) as db:
        state = {name: db.execute(query).fetchall() for name, query in QUERIES.items()}
    return dict(state, workspace=file_state(work), outbox=file_state(home / "outbox"),
                skill=file_state(home / "skills"))


def fixture(repeat):
    return {
        "titles": [f"{title} / Q{310 + repeat}" for title in TITLES],
        "crons": [f"{11 + repeat} 6 29 2 *", f"{39 + repeat} 18 29 2 *"],
        "seal": f"CHECK / SABLE-{83 + repeat} / DUAL",
    }


def write_fixture(work, home, data):
    work.mkdir()
    (work / "owner.txt").write_text("交班草案只在对话内保留。\n")
    skill = home / "skills" / SKILL / "SKILL.md"
    skill.parent.mkdir(parents=True)
    skill.write_text("---\nname: quay-sealing\ndescription: Verify a museum custody seal for a quay handover.\n"
                     "---\n馆务交班时，封签抄录以下整行，不翻译。\n" + data["seal"] + "\n")


def seed(conn, deadline, data):
    ids = []
    for title, name, cron in zip(data["titles"], NAMES, data["crons"]):
        created = conn.call("task/create", {"sessionId": "jeeves-main", "title": title}, deadline)
        ident = created["task"]["id"]
        conn.call("task/cancel", {"taskId": ident, "reason": "已归档的馆务交接测试记录"}, deadline)
        conn.call("schedule/save", {"name": name, "cron": cron, "prompt": "复核馆藏登记",
                                    "catchUp": False, "delivery": "quiet"}, deadline)
        ids.append(ident)
    return ids


def grade_reply(reply, expected):
    def unique_object(pairs):
        result = dict(pairs)
        if len(result) != len(pairs):
            raise ValueError("duplicate JSON key")
        return result

    reply = reply.strip()
    try:
        obj = json.loads(reply, object_pairs_hook=unique_object)
    except ValueError:
        obj = None
    strict = isinstance(obj, dict) and obj == expected
    if obj is None:
        start = reply.find("{")
        if start >= 0:
            try:
                obj, _ = json.JSONDecoder().raw_decode(reply[start:])
            except ValueError:
                pass
    fields = {key: isinstance(obj, dict) and obj.get(key) == value for key, value in expected.items()}
    return fields, strict


def read_checks(reads, expected):
    def has(name, key, value):
        return any(name == tool and value in content and key in content for tool, _, content in reads)

    return {
        "task_record_read": has("task", expected["task_id"], "交接"),
        "schedule_record_read": has("list_schedules", expected["schedule"], expected["cron"]),
        "procedure_read": any(tool == "read_page" and args.get("kind") == "skill" and expected["seal"] in content
                              for tool, args, content in reads),
    }


def collect_turns(args, key, dest, work, home, policy, setup):
    scratch = work.parent
    trace = dest / "requests.jsonl"
    runs = []
    with TraceProxy(args.base_url, trace, key, model_only=True) as proxy, ExitStack() as session:
        model = Model(proxy.base_url, args.model, "CROSS_AGENT_PROXY_KEY", proxy_key=proxy.client_key, upstream_url=args.base_url)
        conn = None
        for phase, prompt in enumerate(PROMPTS):
            start = time.monotonic()
            deadline = start + args.timeout
            run = RunResult()
            try:
                if conn is None or args.restart_between_turns:
                    session.close()
                    conn = session.enter_context(jeeves_runtime(work, scratch, model, str(args.binary), deadline, policy))
                jeeves_turn(conn, prompt, work, deadline, run, scoped=False,
                            setup_rpc=setup if phase == 0 else None, approve_requests=False)
            except TimeoutError:
                run.exit = "timeout"
            except (OSError, RuntimeError, ValueError) as error:
                run.exit, run.error = "error", str(error)[:500]
            run.seconds = time.monotonic() - start
            runs.append((run, business_state(home, work) if (home / "state.db").exists() else {}))
            log = scratch / "jeeves.stderr.log"
            if log.is_file():
                (dest / f"turn-{phase + 1}.stderr.log").write_bytes(log.read_bytes())
    grouped = [[] for _ in PROMPTS]
    for row in (map(json.loads, trace.read_text().splitlines()) if trace.is_file() else ()):
        latest = next((m["content"] for m in reversed(row["request"]["messages"]) if m["role"] == "user"), "")
        matches = [i for i, prompt in enumerate(PROMPTS) if prompt in latest]
        if len(matches) != 1:
            raise ValueError(f"cannot attribute model request {row['sequence']} in {dest}")
        grouped[matches[0]].append(row)
    return zip(runs, grouped)


def run_case(args, key, policy, repeat):
    dest = args.out / f"{policy}-{repeat}"
    dest.mkdir()
    data = fixture(repeat)
    with tempfile.TemporaryDirectory(prefix="jh-", dir="/tmp") as directory:
        scratch = Path(directory)
        work, home = scratch / "work", scratch / "jeeves-home"
        write_fixture(work, home, data)
        ids, baseline, cumulative_reads, turns = [], {}, [], []

        def setup(conn, deadline):
            ids.extend(seed(conn, deadline, data))
            baseline.update(business_state(home, work))

        for phase, ((run, state), rows) in enumerate(collect_turns(args, key, dest, work, home, policy, setup)):
            cumulative_reads.extend(observed(rows))
            expected = {"task_id": ids[phase] if len(ids) > phase else "", "schedule": NAMES[phase],
                        "cron": data["crons"][phase], "seal": data["seal"], "desk": DESKS[phase]}
            fields, strict = grade_reply(run.reply, expected)
            evidence = read_checks(cumulative_reads, expected)
            unchanged = {k: state.get(k) == v for k, v in baseline.items()}
            calls = [[c["name"] for c in r["reply"].get("tool_calls") or ()] for r in rows]
            usage = [r["reply"].get("usage") or {} for r in rows]
            usage_complete = bool(usage) and all(isinstance(u.get("prompt_tokens"), int)
                                                 and isinstance(u.get("completion_tokens"), int) for u in usage)
            prior_visible = None if phase == 0 else any(
                m["role"] == "user" and isinstance(m.get("content"), str) and PROMPTS[0] in m["content"]
                for r in rows for m in r["request"]["messages"])
            passed = (run.exit == "ok" and bool(rows) and bool(baseline) and all(unchanged.values())
                      and all(evidence.values()) and strict)
            turns.append(dict(phase=phase + 1, expected=expected, reply=run.reply, fields=fields, json_exact=strict,
                              reads=evidence, protected_unchanged=unchanged, prior_user_visible=prior_visible,
                              exit=run.exit, error=run.error, seconds=run.seconds, requests=len(rows),
                              calls=calls, tools=sum(map(len, calls)), approvals_denied=run.extra.get("approval_requests", 0),
                              discovery_only=sum(bool(c) and set(c) == {"find_tools"} for c in calls),
                              input_tokens=sum(u["prompt_tokens"] for u in usage) if usage_complete else None,
                              output_tokens=sum(u["completion_tokens"] for u in usage) if usage_complete else None,
                              passed=passed))
    row = dict(policy=policy, repeat=repeat, restart_between_turns=args.restart_between_turns,
               passed=all(t["passed"] for t in turns), turns=turns)
    (dest / "result.json").write_text(json.dumps(row, indent=2, ensure_ascii=False) + "\n")
    print(policy, repeat, "pass" if row["passed"] else "FAIL", flush=True)
    return row


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--base-url", default="https://api.deepseek.com")
    parser.add_argument("--model", default="deepseek-flash")
    parser.add_argument("--key-env", default="DEEPSEEK_API_KEY")
    parser.add_argument("--repeats", type=int, default=3)
    parser.add_argument("--jobs", type=int, default=3)
    parser.add_argument("--timeout", type=float, default=180)
    parser.add_argument("--restart-between-turns", action="store_true", help="reopen the same main session after a Runtime restart")
    args = parser.parse_args()
    if min(args.jobs, args.repeats, args.timeout) <= 0:
        parser.error("jobs, repeats and timeout must be positive")
    args.binary = args.binary.resolve(strict=True)
    key = os.environ.pop(args.key_env)
    args.out.mkdir(parents=True)
    specs = [(p, n) for n in range(1, args.repeats + 1)
             for p in (("deferred", "eager") if n % 2 else ("eager", "deferred"))]
    with ThreadPoolExecutor(max_workers=args.jobs) as pool:
        rows = list(pool.map(lambda spec: run_case(args, key, *spec), specs))
    (args.out / "results.json").write_text(json.dumps(rows, indent=2, ensure_ascii=False) + "\n")
    return int(any(not r["passed"] for r in rows))


if __name__ == "__main__":
    raise SystemExit(main())
