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

QUOTE_REPAIR_MARKER = "[Jeeves quote repair]\n"


def load_jsonl(path: Path) -> list[dict]:
    rows = []
    for line in path.read_text().splitlines():
        try:
            rows.append(json.loads(line))
        except ValueError:
            pass
    return rows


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
    if all("sequence" in row for row in rows):
        rows = sorted(rows, key=lambda row: row["sequence"])
    first = rows[0]["request"]
    sequence = calls(rows)
    seen = collections.Counter(sequence)
    names = [name for name, _ in sequence]
    reads = [args for name, args in sequence if name in ("read_file", "read")]
    inputs = [(row["reply"].get("usage") or {}).get("prompt_tokens") for row in rows]
    known_inputs = [value for value in inputs if isinstance(value, int)]
    repairs = [row for row in rows if any(
        msg.get("role") == "system" and isinstance(msg.get("content"), str)
        and msg["content"].startswith(QUOTE_REPAIR_MARKER)
        for msg in row["request"].get("messages", [])
    )]
    repair_usage = [row["reply"].get("usage") or {} for row in repairs]
    return {
        "requests": len(rows),
        "input_tokens": sum(known_inputs) if known_inputs else None,
        "usage_requests": len(known_inputs),
        "repair_requests": len(repairs),
        "repair_input_tokens": sum(usage.get("prompt_tokens") or 0 for usage in repair_usage),
        "repair_output_tokens": sum(usage.get("completion_tokens") or 0 for usage in repair_usage),
        "repair_usage_requests": sum(all(isinstance(usage.get(key), int) for key in (
            "prompt_tokens", "completion_tokens",
        )) for usage in repair_usage),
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


def trace_runs(root: Path) -> dict[str, list[tuple[str, dict]]]:
    results = root / "results.jsonl"
    agents = {
        f"{row['agent']}-{row['task']}-{row['repeat']}": row["agent"]
        for row in load_jsonl(results)
    } if results.is_file() else {}
    per_agent: dict[str, list[tuple[str, dict]]] = collections.defaultdict(list)
    for trace in sorted(root.glob("logs/*/requests.jsonl")):
        rows = [r for r in load_jsonl(trace) if r.get("request", {}).get("messages")]
        if not rows:
            continue
        name = trace.parent.name
        agent = agents.get(name)
        if agent is None:
            agent = "deepseek-harness" if name.startswith("deepseek-harness-") else name.partition("-")[0]
        per_agent[agent].append((name[len(agent) + 1:], run_summary(rows)))
    return per_agent


def aggregate(per_agent: dict[str, list[tuple[str, dict]]]) -> dict[str, dict]:
    summaries = {}
    for agent, runs in per_agent.items():
        rows = [row for _, row in runs]
        requests = [row["requests"] for row in rows]
        inputs = [row["input_tokens"] for row in rows if row["input_tokens"] is not None]
        summaries[agent] = {
            "runs": len(rows),
            "requests": sum(requests),
            "mean_requests": statistics.mean(requests),
            "median_requests": statistics.median(requests),
            "total_input_tokens": sum(inputs) if inputs else None,
            "usage_requests": sum(row["usage_requests"] for row in rows),
        }
        for key in ("calls", "parallel_rounds", "duplicate_calls", "rereads", "system_chars",
                    "tool_count", "tool_chars", "first_chars", "last_chars", "model_seconds"):
            summaries[agent][key] = statistics.mean(row[key] for row in rows)
    return summaries


def markdown(summaries: dict[str, dict]) -> str:
    columns = {"mean_requests": "Mean requests", "median_requests": "Median requests", "calls": "Mean calls",
               "system_chars": "System chars", "tool_chars": "Tool chars", "first_chars": "First request chars",
               "parallel_rounds": "Parallel rounds", "duplicate_calls": "Duplicate calls", "rereads": "Rereads",
               "tool_count": "Tools", "last_chars": "Last request chars", "model_seconds": "Model seconds"}
    lines = [
        "| Agent | Runs with traces | " + " | ".join(columns.values()) + " | Total input tokens | Input usage coverage |",
        "|---|---|" + "---|" * (len(columns) + 2),
    ]
    for agent, summary in summaries.items():
        metrics = " | ".join(f"{summary[key]:,.1f}" for key in columns)
        tokens = summary["total_input_tokens"]
        total = f"{tokens:,}" if tokens is not None else "—"
        lines.append(f"| {agent} | {summary['runs']} | {metrics} | {total} | {summary['usage_requests']}/{summary['requests']} |")
    return "\n".join(lines)


def quote_repairs(per_agent: dict[str, list[tuple[str, dict]]]) -> list[dict]:
    return [
        {"agent": agent, "run": name, **{key: value for key, value in row.items() if key.startswith("repair_")}}
        for agent, runs in per_agent.items() for name, row in runs
    ]


def markdown_quote_repairs(rows: list[dict]) -> str:
    lines = [
        "| Agent | Run | Repair requests | Repair input tokens | Repair output tokens | Usage coverage |",
        "|---|---|---:|---:|---:|---|",
    ]
    for row in rows:
        requests, usage = row["repair_requests"], row["repair_usage_requests"]
        inputs = f"{row['repair_input_tokens']:,}" if usage or not requests else "—"
        outputs = f"{row['repair_output_tokens']:,}" if usage or not requests else "—"
        lines.append(f"| {row['agent']} | {row['run']} | {requests} | {inputs} | {outputs} | {usage}/{requests} |")
    return "\n".join(lines)


def main() -> int:
    if len(sys.argv) != 2:
        print(__doc__)
        return 2
    root = Path(sys.argv[1])
    per_agent = trace_runs(root)
    if not per_agent:
        print(f"no traces under {root}/logs")
        return 1
    print(markdown(aggregate(per_agent)))
    repairs = quote_repairs(per_agent)
    if any(row["repair_requests"] for row in repairs):
        print("\n## Quote repair\n")
        print(markdown_quote_repairs(repairs))
    print()
    for agent, runs in sorted(per_agent.items()):
        print(f"## {agent}")
        for name, summary in runs:
            print(f"- {name}: {summary['requests']} requests, {summary['calls']} calls: {' '.join(summary['sequence'])}")
        print()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
