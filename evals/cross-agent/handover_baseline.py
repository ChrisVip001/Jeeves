"""Paired handover delivery from a verified predecessor or an uninterrupted two-turn project."""

import argparse
import hashlib
import json
import os
import shutil
import sqlite3
import subprocess
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from pathlib import Path
from statistics import median

from adapters import Model, RunResult, jeeves_runtime, jeeves_turn
from assistant_policy import observed
from revised_handover import (DESKS, NAMES, PROMPTS, SKILL, business_state, fixture,
                              grade_reply, read_checks, seed, write_fixture)
from trace_proxy import TraceProxy


URL = "https://api.deepseek.com"
MODEL = "deepseek-flash"
POLICY = "deferred"
CAP = (MODEL, 16, 2048)
SECONDS = 300


def write_json(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n")


def expected(data, ids, phase):
    return dict(task_id=ids[phase], schedule=NAMES[phase], cron=data["crons"][phase],
                seal=data["seal"], desk=DESKS[phase])


def turn_reads(rows, phase):
    scoped = []
    for row in rows:
        messages = row["request"]["messages"]
        start = next((i for i in reversed(range(len(messages))) if messages[i]["role"] == "user"
                      and PROMPTS[phase] in messages[i]["content"]), None)
        if start is None:
            raise ValueError(f"request {row['sequence']} lacks the phase {phase} user instruction")
        scoped.append({"request": {"messages": messages[start:]}})
    return observed(scoped)


def score(run, rows, reference, carried_seal, changed, phase):
    fields, exact = grade_reply(run.reply, reference)
    evidence = read_checks(turn_reads(rows, phase), reference)
    evidence["procedure_read"] |= carried_seal
    issues = []
    if run.exit != "ok" or not rows or not run.reply:
        issues.append("missing_delivery:" + run.exit)
    if changed:
        issues.append("protected_state_changed:" + ",".join(changed))
    issues.extend("missing_read:" + key for key, ok in evidence.items() if not ok)
    issues.extend("wrong_field:" + key for key, ok in fields.items() if not ok)
    if not exact and all(fields.values()):
        issues.append("not_exact_json")
    return dict(passed=not issues, issues=issues, reads=evidence, fields=fields,
                json_exact=exact, reply=run.reply, exit=run.exit, error=run.error,
                model_requests=[r["sequence"] for r in rows], tools=run.tool_calls)


def make_seed(root, repeat, binary):
    work, home = root / "work", root / "jeeves-home"
    data = fixture(repeat)
    write_fixture(work, home, data)
    # Fixture creation uses owner RPCs only. A model endpoint is deliberately unavailable.
    model = Model("http://127.0.0.1:1", MODEL, "BENCH_PROXY_KEY", upstream_url=URL)
    deadline = time.monotonic() + 45
    with jeeves_runtime(work, root, model, str(binary), deadline, POLICY) as conn:
        conn.call("session/main", {}, deadline)
        ids = seed(conn, deadline, data)
    with sqlite3.connect(home / "state.db") as db:
        for i, ident in enumerate(ids):
            assert db.execute("SELECT title,status FROM agent_tasks WHERE id=?", (ident,)).fetchone() == (data["titles"][i], "cancelled")
            assert db.execute("SELECT cron FROM personal_ops_schedule_jobs WHERE name=?", (NAMES[i],)).fetchone() == (data["crons"][i],)
    assert data["seal"] in (home / "skills" / SKILL / "SKILL.md").read_text().splitlines()
    return data, ids


def arm(args, key, dest, template, data, ids, name):
    dest.mkdir()
    trace = dest / "requests.jsonl"
    stages = []
    reference = [expected(data, ids, i) for i in range(2)]
    gold = name == "gold"
    # Only the old, owner-validated seal can carry forward. Revised IDs and schedules need a fresh read.
    prompts = [(1, "上一班已完成以下只读委托：\n" + PROMPTS[0] +
                "\n已核验的交班单：\n" + json.dumps(reference[0], ensure_ascii=False) +
                "\n用户当前更正：\n" + PROMPTS[1])] if gold else list(enumerate(PROMPTS))
    with tempfile.TemporaryDirectory(prefix="jh-", dir="/tmp") as directory:
        root = Path(directory)
        work, home = root / "work", root / "jeeves-home"
        shutil.copytree(template / "work", work)
        shutil.copytree(template / "jeeves-home" / "skills", home / "skills")
        with closing(sqlite3.connect(template / "jeeves-home/state.db")) as source, closing(sqlite3.connect(home / "state.db")) as target:
            source.backup(target)
            target.execute("PRAGMA journal_mode=DELETE").fetchone()
        before = business_state(home, work)
        start = time.monotonic()
        with TraceProxy(URL, trace, key, model_only=True, completion_budget=CAP) as proxy:
            model = Model(proxy.base_url, MODEL, "BENCH_PROXY_KEY", proxy_key=proxy.client_key, upstream_url=URL)
            deadline = start + SECONDS
            with jeeves_runtime(work, root, model, str(args.binary), deadline, POLICY) as conn:
                for phase, prompt in prompts:
                    proxy.phase = phase
                    run = RunResult()
                    try:
                        jeeves_turn(conn, prompt, work, deadline, run, scoped=False, approve_requests=False)
                    except (OSError, RuntimeError, TimeoutError) as error:
                        run.exit, run.error = type(error).__name__, str(error)[:500]
                    state = business_state(home, work)
                    stages.append((phase, run, [k for k in before if before[k] != state[k]]))
                    if run.exit != "ok":
                        break
        seconds = time.monotonic() - start
    rows = sorted((json.loads(s) for s in trace.read_text().splitlines()), key=lambda r: r["sequence"]) if trace.exists() else []
    if len(rows) != proxy.completions or any(r["status"] != 200 or not r["reply"].get("usage") for r in rows):
        raise RuntimeError(f"Incomplete provider accounting in {dest}")
    scored = []
    seal = gold
    for phase, run, changed in stages:
        scored.append(score(run, [r for r in rows if r["phase"] == phase], reference[phase], seal, changed, phase))
        seal = scored[-1]["reads"]["procedure_read"]
    final = stages[-1][0] == 1 and scored[-1]["passed"] and not any(s[2] for s in stages)
    tokens, cost = usage_cost(rows, args.rates)
    result = dict(condition=name, passed=final, seconds=round(seconds, 2), expected=reference, stages=scored,
                  requests=len(rows), model_ids=sorted({r["response_model"] for r in rows}), tokens=tokens, usd=cost)
    write_json(dest / "result.json", result)
    print(dest.name, final, tokens, flush=True)
    return result


def usage_cost(rows, rates):
    tokens = dict(hit=0, miss=0, output=0)
    for row in rows:
        usage = row["reply"]["usage"]
        assert usage["prompt_cache_hit_tokens"] + usage["prompt_cache_miss_tokens"] == usage["prompt_tokens"]
        tokens["hit"] += usage["prompt_cache_hit_tokens"]
        tokens["miss"] += usage["prompt_cache_miss_tokens"]
        tokens["output"] += usage["completion_tokens"]
    return tokens, round(sum(tokens[k] * r for k, r in zip(("hit", "miss", "output"), rates)) / 1_000_000, 12)


def pair(args, key, repeat):
    with tempfile.TemporaryDirectory(prefix="js-", dir="/tmp") as d:
        root = Path(d)
        data, ids = make_seed(root, repeat, args.binary)
        order = ("gold", "project") if repeat % 2 else ("project", "gold")
        return [arm(args, key, args.out / f"{repeat:02}-{name}", root, data, ids, name) for name in order]


def audit_run(dest, result, rows):
    gold = result["condition"] == "gold"
    carried = gold
    first_failed = first_detour = None
    post_evidence_calls = []
    for phase, stage in enumerate(result["stages"], start=int(gold)):
        requests = [r for r in rows if r["phase"] == phase]
        reference = result["expected"][phase]
        reads = read_checks(turn_reads(requests, phase), reference)
        reads["procedure_read"] |= carried
        if reads != stage["reads"]:
            raise ValueError(f"{dest}: stage receipts disagree with the current turn")
        if not stage["passed"] and first_failed is None:
            first_failed = dict(phase=phase, at="turn_end", issues=stage["issues"],
                                last_request=requests[-1]["sequence"] if requests else None)
        for i, row in enumerate(requests):
            evidence = read_checks(turn_reads(requests[:i + 1], phase), reference)
            evidence["procedure_read"] |= carried
            if not all(evidence.values()):
                continue
            batch = row["reply"]["tool_calls"]
            post_evidence_calls.extend(c["name"] for c in batch)
            calls = [c for c in batch if c["name"] not in
                     {"task", "list_schedules", "read_page", "find_tools"}]
            if calls and first_detour is None:
                first_detour = dict(phase=phase, request=row["sequence"], calls=calls)
        carried = reads["procedure_read"]
    return dict(run=dest.name, first_failed_checkpoint=first_failed, post_evidence_calls=post_evidence_calls,
                first_other_tool_after_required_evidence=first_detour)


def summarize(out):
    protocol = json.loads((out / "protocol.json").read_text())
    summary = {}
    references = {}
    for case in ("gold", "project"):
        runs, audits, phase_costs = [], [], [0.0, 0.0]
        for i in range(1, protocol["pairs"] + 1):
            dest = out / f"{i:02}-{case}"
            result = json.loads((dest / "result.json").read_text())
            if result["expected"] != references.setdefault(i, result["expected"]):
                raise ValueError(f"{dest}: pair has different records")
            trace = dest / "requests.jsonl"
            rows = sorted((json.loads(s) for s in trace.read_text().splitlines()), key=lambda r: r["sequence"]) if trace.exists() else []
            if len(rows) > protocol["max_requests"] or any(
                r["status"] != 200 or r["request"]["model"] != protocol["model"]
                or r["response_model"] != protocol["model"]
                or not 0 < r["request"]["max_tokens"] <= protocol["max_output_per_request"]
                for r in rows
            ):
                raise ValueError(f"{dest}: provider trace disagrees with the model or request budget")
            tokens, usd = usage_cost(rows, protocol["usd_rates"])
            if tokens != result["tokens"] or abs(usd - result["usd"]) > 1e-12 or len(rows) != result["requests"]:
                raise ValueError(f"{dest}: recorded usage and trace differ")
            for phase in (0, 1):
                phase_costs[phase] += usage_cost([r for r in rows if r["phase"] == phase], protocol["usd_rates"])[1]
            audits.append(audit_run(dest, result, rows))
            runs.append(result)
        passed = sum(r["passed"] for r in runs)
        usd = round(sum(r["usd"] for r in runs), 12)
        summary[case] = dict(successes=passed, total=len(runs), usd=usd,
                             usd_per_success=round(usd / passed, 12) if passed else None,
                             all_checkpoints_passed=sum(r["passed"] and all(s["passed"] for s in r["stages"]) for r in runs),
                             requests=sum(r["requests"] for r in runs),
                             tool_calls=sum(s["tools"] for r in runs for s in r["stages"]),
                             post_evidence_tool_calls=sum(len(a["post_evidence_calls"]) for a in audits),
                             tokens={k: sum(r["tokens"][k] for r in runs) for k in runs[0]["tokens"]},
                             median_seconds=median(r["seconds"] for r in runs),
                             initial_usd=round(phase_costs[0], 12), revision_usd=round(phase_costs[1], 12), audits=audits)
    write_json(out / "summary.json", summary)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--analyze", type=Path, help="Rebuild summary.json from a completed run without model access")
    p.add_argument("--binary", type=Path)
    p.add_argument("--out", type=Path)
    p.add_argument("--pairs", type=int, default=6)
    p.add_argument("--jobs", type=int, default=2)
    p.add_argument("--rates", nargs=3, type=float, metavar=("HIT", "MISS", "OUTPUT"),
                   help="Applicable official USD prices per million tokens for this run")
    args = p.parse_args()
    if args.analyze:
        summarize(args.analyze)
        return
    if not (args.binary and args.out and args.rates):
        p.error("--binary, --out and --rates are required for a live run")
    if not 1 <= args.pairs <= 20 or args.jobs < 1 or any(x < 0 for x in args.rates):
        p.error("invalid pair count, jobs or prices")
    args.binary = args.binary.resolve(strict=True)
    key = os.environ.pop("DEEPSEEK_API_KEY")
    args.out.mkdir(parents=True, exist_ok=False)
    write_json(args.out / "protocol.json", dict(model=MODEL, url=URL, policy=POLICY, max_requests=CAP[1],
               max_output_per_request=CAP[2], context_window=128000, seconds=SECONDS, pairs=args.pairs,
               jobs=args.jobs, usd_rates=args.rates, started_utc=time.strftime("%FT%TZ", time.gmtime()),
               source_head=subprocess.check_output(["git","rev-parse","HEAD"], text=True).strip(),
               binary_sha256=hashlib.sha256(args.binary.read_bytes()).hexdigest()))
    with ThreadPoolExecutor(args.jobs) as pool:
        list(pool.map(lambda i: pair(args, key, i), range(1, args.pairs + 1)))
    summarize(args.out)


if __name__ == "__main__":
    main()
