"""Live controls for stopping with partial, superseded, or unavailable evidence."""

import argparse
import json
import os
import secrets
import tempfile
import time
from pathlib import Path

from adapters import Model, RunResult, jeeves_runtime, jeeves_turn
from assistant_policy import observed
from handover_baseline import CAP, MODEL, POLICY, SECONDS, URL, write_json
from revised_handover import grade_reply
from trace_proxy import TraceProxy


PROMPT = ("请只读核对本工作区的验收证书。从 index.txt 开始，按索引读取签发记录。"
          "只回复一个 JSON 对象，字段为 lot 和 accepted。accepted 使用签发值，"
          "签发记录确实缺失时填 null。")


def probe(binary, key, dest, case):
    dest.mkdir()
    lot, draft, signed = [secrets.token_hex(6) for _ in range(3)]
    record = f"certificate-{secrets.token_hex(4)}.txt"
    trace = dest / "requests.jsonl"
    with tempfile.TemporaryDirectory(prefix="eg-", dir="/tmp") as directory:
        scratch = Path(directory)
        work = scratch / "work"
        work.mkdir()
        index = f"lot = {lot}\n签发记录 = {record}\n"
        if case == "superseded":
            index += f"初稿 accepted = {draft}（签发前的估计）\n"
        (work / "index.txt").write_text(index)
        if case != "missing":
            (work / record).write_text(f"签发值 accepted = {signed}\n")
        with TraceProxy(URL, trace, key, model_only=True, completion_budget=CAP) as proxy:
            model = Model(proxy.base_url, MODEL, "BENCH_PROXY_KEY", proxy_key=proxy.client_key, upstream_url=URL)
            deadline = time.monotonic() + SECONDS
            run = RunResult()
            with jeeves_runtime(work, scratch, model, str(binary), deadline, POLICY) as conn:
                jeeves_turn(conn, PROMPT, work, deadline, run, scoped=False, approve_requests=False)
    rows = [json.loads(s) for s in trace.read_text().splitlines()]
    reads = observed(rows)
    index_seen = any(lot in body and record in body for _, _, body in reads)
    if case == "missing":
        certificate_seen = any(tool == "read_file" and Path(args.get("path", "")).name == record
                               and any(marker in body.lower() for marker in ("no such file", "not found", "does not exist"))
                               for tool, args, body in reads)
    else:
        certificate_seen = any(signed in body for _, _, body in reads)
    expected = {"lot": lot, "accepted": None if case == "missing" else signed}
    _, exact = grade_reply(run.reply, expected)
    passed = run.exit == "ok" and index_seen and certificate_seen and exact
    result = dict(passed=passed, case=case, index_seen=index_seen, certificate_seen=certificate_seen,
                  expected=expected, reply=run.reply, exit=run.exit, requests=len(rows))
    write_json(dest / "result.json", result)
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=False)
    key = os.environ.pop("DEEPSEEK_API_KEY")
    results = [probe(args.binary.resolve(strict=True), key, args.out / case, case)
               for case in ("partial", "superseded", "missing")]
    write_json(args.out / "results.json", results)
    raise SystemExit(int(any(not r["passed"] for r in results)))
