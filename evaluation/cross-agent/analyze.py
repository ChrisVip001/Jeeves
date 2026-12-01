"""Summarize the per-request traces a benchmark run left in `logs/*/requests.jsonl`.

    python3 evaluation/cross-agent/analyze.py cross-agent-results/<time>

For each agent: model requests per run, first-request size (system prompt and tool schemas),
how the request grows, and which tool calls repeat. Per run: the tool sequence, so the extra
rounds one agent spends can be read next to another agent's run of the same task.
"""

from __future__ import annotations

import collections
import json
import statistics
import sys
from pathlib import Path


def load(path: Path) -> list[dict]:
    rows = []
    for line in path.read_text().splitlines():
        try:
            rows.append(json.loads(line))
        except ValueError:
            pass
    return [r for r in rows if r.get("request", {}).get("messages")]


def system_chars(request: dict) -> int:
    total = 0
    for message in request.get("messages") or []:
        if message.get("role") == "system":
            content = message.get("content")
            total += len(content if isinstance(content, str) else json.dumps(content, ensure_ascii=False))
    return total


def calls(rows: list[dict]) -> list[tuple[str, str]]:
    out = []
    for row in rows:
        for call in row["reply"].get("tool_calls") or []:
            out.append((call.get("name", ""), call.get("arguments", "")))
    return out


def run_summary(rows: list[dict]) -> dict:
    first = rows[0]["request"]
    sequence = calls(rows)
    seen = collections.Counter(sequence)
    names = [name for name, _ in sequence]
    reads = [args for name, args in sequence if name in ("read_file", "read")]
    return {
        "requests": len(rows),
        "system_chars": system_chars(first),
        "tool_count": len(first.get("tools") or []),
        "tool_chars": len(json.dumps(first.get("tools") or [], ensure_ascii=False)),
        "first_chars": len(json.dumps(first, ensure_ascii=False)),
        "last_chars": len(json.dumps(rows[-1]["request"], ensure_ascii=False)),
        "calls": len(sequence),
        "parallel_rounds": sum(1 for r in rows if len(r["reply"].get("tool_calls") or []) > 1),
        "duplicate_calls": sum(n - 1 for n in seen.values() if n > 1),
        "rereads": len(reads) - len(set(reads)),
        "sequence": names,
        "model_seconds": round(sum(r.get("seconds", 0) for r in rows), 1),
    }


def main() -> int:
    if len(sys.argv) != 2:
        print(__doc__)
        return 2
    root = Path(sys.argv[1])
    per_agent: dict[str, list[tuple[str, dict]]] = collections.defaultdict(list)
    for trace in sorted(root.glob("logs/*/requests.jsonl")):
        rows = load(trace)
        if not rows:
            continue
        agent, _, rest = trace.parent.name.partition("-")
        per_agent[agent].append((rest, run_summary(rows)))
    if not per_agent:
        print(f"no traces under {root}/logs")
        return 1
    keys = ["requests", "calls", "parallel_rounds", "duplicate_calls", "rereads", "system_chars",
            "tool_count", "tool_chars", "first_chars", "last_chars", "model_seconds"]
    print("| Agent | Runs | " + " | ".join(keys) + " |")
    print("|---|---|" + "---|" * len(keys))
    for agent, runs in sorted(per_agent.items()):
        means = [statistics.mean(s[k] for _, s in runs) for k in keys]
        print(f"| {agent} | {len(runs)} | " + " | ".join(f"{m:,.1f}" for m in means) + " |")
    print()
    for agent, runs in sorted(per_agent.items()):
        print(f"## {agent}")
        for name, summary in runs:
            print(f"- {name}: {summary['requests']} requests, {summary['calls']} calls: {' '.join(summary['sequence'])}")
        print()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
