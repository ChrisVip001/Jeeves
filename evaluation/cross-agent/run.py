"""Run the same tasks through five coding agents on the same model.

Each run copies a task's `files/` into a fresh directory (then runs its `setup.sh` there, if any),
hands `prompt.md` to one agent, then runs the task's `check.sh` in that directory. The check lives outside the work directory, so the agent
never sees it. Results go to `<out>/results.jsonl`, `<out>/report.json` and `<out>/report.md`.

`--self-test` needs no agent or key: it checks that every task's `check.sh` fails on the untouched
files and passes once `solution/` (overlay files, then `solution/apply.sh` if present) is applied.

Example:
    DEEPSEEK_API_KEY=... python3 evaluation/cross-agent/run.py \
        --base-url https://api.deepseek.com --model deepseek-v4-pro --key-env DEEPSEEK_API_KEY
"""

from __future__ import annotations

import argparse
import concurrent.futures
import dataclasses
import json
import os
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import adapters  # noqa: E402
import analyze  # noqa: E402
from acceptance_probe import AcceptanceProbe  # noqa: E402
from research_sandbox import ResearchSandbox  # noqa: E402
from trace_proxy import TraceProxy  # noqa: E402

HERE = Path(__file__).resolve().parent
AGENTS = {
    "jeeves": adapters.run_jeeves,
    "opencode": adapters.run_opencode,
    "hermes": adapters.run_hermes,
    "deepseek-harness": adapters.run_deepseek_harness,
    "pi": adapters.run_pi,
}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--base-url", help="OpenAI-compatible endpoint shared by all agents")
    parser.add_argument("--model")
    parser.add_argument("--key-env", help="name of the env var holding the API key")
    parser.add_argument("--suite", choices=["coding", "deep-research", "all"], default="all")
    parser.add_argument("--level", choices=["basic", "hard", "all"], default="all")
    parser.add_argument("--self-test", action="store_true", help="validate the tasks' checks, run no agent")
    parser.add_argument("--context-window", type=int, default=128000)
    parser.add_argument("--agents", default=",".join(AGENTS))
    parser.add_argument("--tasks", default="", help="comma-separated task names (default: all)")
    parser.add_argument("--repeats", type=int, default=3)
    parser.add_argument("--timeout", type=float, default=900, help="seconds per run")
    parser.add_argument("--jobs", type=int, default=1, help="runs in parallel")
    parser.add_argument("--jeeves-bin", default=shutil.which("jeeves") or "jeeves")
    parser.add_argument("--jeeves-tool-policy", choices=["eager", "deferred"], help="override the Runtime default")
    parser.add_argument("--jeeves-soul", type=Path, help="seed isolated SOUL.md for persona comparisons")
    parser.add_argument("--jeeves-foreground-timeout", type=int, metavar="SECONDS",
                        help="cap the time a Jeeves foreground tool command can run (1–300)")
    parser.add_argument("--jeeves-acceptance-stop", action="store_true",
                        help="offer the unchanged coding checker as a private workspace acceptance peer")
    parser.add_argument("--research-toolchain", action="append", default=[], type=Path,
                        help="additional read-only agent installation path for Deep Research")
    parser.add_argument("--out", type=Path, default=Path("cross-agent-results") / time.strftime("%Y%m%d-%H%M%S"))
    parser.add_argument("--keep", action="store_true", help="keep work directories for inspection")
    args = parser.parse_args()
    if args.jeeves_foreground_timeout is not None and not 1 <= args.jeeves_foreground_timeout <= 300:
        parser.error("--jeeves-foreground-timeout must be between 1 and 300 seconds")

    tasks = sorted(p.name for p in (HERE / "tasks").iterdir() if (p / "prompt.md").is_file())
    if args.suite != "all":
        tasks = [t for t in tasks if suite(t) == args.suite]
    if args.level != "all":
        tasks = [t for t in tasks if level(t) == args.level]
    if args.tasks:
        wanted = [t.strip() for t in args.tasks.split(",") if t.strip()]
        missing = [t for t in wanted if t not in tasks]
        if missing:
            parser.error(f"unknown tasks for --suite {args.suite} and --level {args.level}: {', '.join(missing)}")
        tasks = wanted
    if not tasks:
        parser.error("no tasks match the selected suite and level")
    if args.self_test:
        return self_test(tasks)
    if args.jeeves_acceptance_stop and (sys.platform != "darwin" or any(suite(t) != "coding" for t in tasks)):
        parser.error("Jeeves acceptance stop requires the macOS checker sandbox and coding tasks")
    if any(suite(task) == "deep-research" for task in tasks) and sys.platform != "darwin":
        parser.error("Deep Research model runs require the macOS benchmark sandbox")
    for name in ("base_url", "model", "key_env"):
        if not getattr(args, name):
            parser.error(f"--{name.replace('_', '-')} is required")
    api_key = os.environ.pop(args.key_env, "")
    if not api_key:
        parser.error(f"{args.key_env} is not set")
    agents = [a.strip() for a in args.agents.split(",") if a.strip()]
    unknown = [a for a in agents if a not in AGENTS]
    if unknown:
        parser.error(f"unknown agents: {', '.join(unknown)} (choose from {', '.join(AGENTS)})")

    model = adapters.Model(args.base_url, args.model, "CROSS_AGENT_PROXY_KEY", args.context_window)
    args.out.mkdir(parents=True, exist_ok=True)
    runs = [(task, agent, n) for task in tasks for agent in agents for n in range(1, args.repeats + 1)]
    print(f"{len(runs)} runs: {len(tasks)} tasks x {len(agents)} agents x {args.repeats} repeats -> {args.out}")

    results = []
    with open(args.out / "results.jsonl", "w") as sink:
        with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, args.jobs)) as pool:
            futures = [pool.submit(run_one, task, agent, n, model, args, api_key) for task, agent, n in runs]
            for future in concurrent.futures.as_completed(futures):
                row = future.result()
                results.append(row)
                sink.write(json.dumps(row, ensure_ascii=False) + "\n")
                sink.flush()
                verdict = "PASS" if row["passed"] else "fail"
                print(f"  {row['agent']:9} {row['task']:22} #{row['repeat']} {verdict:4} {row['seconds']:7.1f}s {row['exit']}")

    report = summarize(results, agents, tasks, model, args)
    trace_runs = analyze.trace_runs(args.out)
    traces = analyze.aggregate(trace_runs)
    report["traces"] = {agent: traces[agent] for agent in agents if agent in traces}
    if any(suite(task) == "deep-research" for task in tasks):
        research = {f"{row['task']}-{row['repeat']}" for row in results if row["suite"] == "deep-research"}
        report["quote_repairs"] = [row for row in analyze.quote_repairs(trace_runs)
                                   if row["agent"] == "jeeves" and row["run"] in research]
    (args.out / "report.json").write_text(json.dumps(report, indent=2, ensure_ascii=False))
    (args.out / "report.md").write_text(markdown(report))
    print()
    print(markdown(report))
    return 0


def metadata(task: str) -> dict:
    meta = HERE / "tasks" / task / "meta.json"
    return json.loads(meta.read_text()) if meta.is_file() else {}


def level(task: str) -> str:
    return metadata(task).get("level", "basic")


def suite(task: str) -> str:
    return metadata(task).get("suite", "coding")


def prepare(task_dir: Path, work: Path, *, git: bool = True) -> None:
    """Copy the task's starting files into `work`, run its `setup.sh`, and commit the result."""
    if (task_dir / "files").is_dir():
        shutil.copytree(task_dir / "files", work)
    else:
        work.mkdir(parents=True)
    if (task_dir / "setup.sh").is_file():
        subprocess.run(["bash", str(task_dir / "setup.sh")], cwd=work, check=True, capture_output=True)
    if not git:
        return
    subprocess.run(["git", "init", "-q"], cwd=work, check=False)
    subprocess.run(["git", "add", "-A"], cwd=work, check=False)
    subprocess.run(
        ["git", "-c", "user.name=bench", "-c", "user.email=bench@localhost", "commit", "-qm", "start"],
        cwd=work,
        check=False,
        capture_output=True,
    )


def check(task_dir: Path, work: Path) -> subprocess.CompletedProcess:
    try:
        return subprocess.run(["bash", str(task_dir / "check.sh")], cwd=work, capture_output=True, text=True, timeout=300)
    except subprocess.TimeoutExpired as error:
        return subprocess.CompletedProcess(error.cmd, 124, "", "check.sh timed out after 300s")


def self_test(tasks: list[str]) -> int:
    bad = 0
    for task in tasks:
        task_dir = HERE / "tasks" / task
        with tempfile.TemporaryDirectory(dir="/tmp") as scratch:
            work = Path(scratch) / "work"
            prepare(task_dir, work)
            untouched = check(task_dir, work).returncode
        solution = task_dir / "solution"
        solved = None
        detail = ""
        if solution.is_dir():
            with tempfile.TemporaryDirectory(dir="/tmp") as scratch:
                work = Path(scratch) / "work"
                prepare(task_dir, work)
                shutil.copytree(solution, work, dirs_exist_ok=True, ignore=shutil.ignore_patterns("apply.sh"))
                if (solution / "apply.sh").is_file():
                    subprocess.run(["bash", str(solution / "apply.sh")], cwd=work, check=True, capture_output=True)
                    (work / "apply.sh").unlink(missing_ok=True)
                result = check(task_dir, work)
                solved = result.returncode
                detail = (result.stdout + result.stderr).strip()[-600:]
        ok = untouched != 0 and solved in (None, 0)
        bad += not ok
        solved_text = "no solution/" if solved is None else ("passes solved" if solved == 0 else "FAILS SOLVED")
        untouched_text = "fails untouched" if untouched else "PASSES UNTOUCHED"
        print(f"{'ok ' if ok else 'BAD'} {task:24} [{level(task)}] {untouched_text}, {solved_text}")
        if solved not in (None, 0) and detail:
            print("    " + detail.replace("\n", "\n    "))
    return 1 if bad else 0


def run_one(task: str, agent: str, repeat: int, model: adapters.Model, args, api_key: str) -> dict:
    task_dir = HERE / "tasks" / task
    research = suite(task) == "deep-research"
    scratch = Path(tempfile.mkdtemp(prefix=f"xa-{agent}-", dir="/tmp"))
    if research:
        scratch = scratch.resolve()
    work = scratch / "work"
    prepare(task_dir, work, git=not research)
    prompt = (task_dir / "prompt.md").read_text().strip()
    runner = AGENTS[agent]
    logs = args.out / "logs" / f"{agent}-{task}-{repeat}"
    logs.mkdir(parents=True, exist_ok=True)
    try:
        with TraceProxy(model.base_url, logs / "requests.jsonl", api_key, model_only=research) as proxy:
            sandbox = ResearchSandbox(scratch, proxy.base_url, args.research_toolchain) if research else None
            traced = dataclasses.replace(model, upstream_url=model.base_url, base_url=proxy.base_url, proxy_key=proxy.client_key, sandbox=sandbox)
            if agent == "jeeves":
                kwargs = {
                    "binary": args.jeeves_bin,
                    "tool_policy": args.jeeves_tool_policy,
                    "soul": args.jeeves_soul,
                    "foreground_timeout": args.jeeves_foreground_timeout,
                }
                if args.jeeves_acceptance_stop:
                    with AcceptanceProbe(work, task_dir / "check.sh", logs / "acceptance.jsonl") as probe:
                        result = runner(prompt, work, scratch, traced, args.timeout, **kwargs,
                                        acceptance_socket=probe.path)
                else:
                    result = runner(prompt, work, scratch, traced, args.timeout, **kwargs)
            else:
                result = runner(prompt, work, scratch, traced, args.timeout)
    except Exception as error:
        result = adapters.RunResult(exit="harness-error", error=str(error)[:500])
    checked = check(task_dir, work)
    for log in [*scratch.glob("*.log"), *scratch.glob("*.jsonl")]:
        if not log.is_symlink() and log.is_file():
            shutil.copy(log, logs / log.name)
    (logs / "check.log").write_text(checked.stdout + checked.stderr)
    if research:
        findings = work / "findings.json"
        if checked.returncode == 0:
            shutil.copyfile(findings, logs / findings.name)
    else:
        (logs / "diff.patch").write_text(
            subprocess.run(["git", "diff"], cwd=work, capture_output=True, text=True).stdout
        )
    if not args.keep:
        shutil.rmtree(scratch, ignore_errors=True)
    row = {
        "task": task, "agent": agent, "repeat": repeat, "level": level(task), "suite": suite(task),
        "passed": checked.returncode == 0,
    }
    row.update(dataclasses.asdict(result))
    row["reply"] = row["reply"][:2000]
    return row


def summarize(results: list[dict], agents: list[str], tasks: list[str], model, args) -> dict:
    per_agent = {}
    for agent in agents:
        rows = [r for r in results if r["agent"] == agent]
        per_task = {}
        for task in tasks:
            task_rows = [r for r in rows if r["task"] == task]
            per_task[task] = sum(r["passed"] for r in task_rows) / len(task_rows) if task_rows else None
        rates = [v for v in per_task.values() if v is not None]
        by_level = {}
        for name in ("basic", "hard"):
            level_rates = [per_task[t] for t in tasks if level(t) == name and per_task[t] is not None]
            if level_rates:
                by_level[name] = statistics.mean(level_rates)
        per_agent[agent] = {
            "pass_rate": statistics.mean(rates) if rates else 0.0,
            "pass_rate_by_level": by_level,
            "runs": len(rows),
            "passed": sum(r["passed"] for r in rows),
            "median_seconds": statistics.median(r["seconds"] for r in rows) if rows else 0.0,
            "mean_input_tokens": statistics.mean(r["input_tokens"] for r in rows) if rows else 0.0,
            "mean_output_tokens": statistics.mean(r["output_tokens"] for r in rows) if rows else 0.0,
            "mean_tool_calls": statistics.mean(r["tool_calls"] for r in rows) if rows else 0.0,
            "exits": {e: sum(1 for r in rows if r["exit"] == e) for e in sorted({r["exit"] for r in rows})},
            "per_task": per_task,
        }
    return {
        "model": {"base_url": model.base_url, "model": model.model},
        "suite": args.suite,
        "jeeves_tool_policy": args.jeeves_tool_policy or "runtime-default",
        "jeeves_soul": args.jeeves_soul.name if args.jeeves_soul else "built-in",
        "jeeves_foreground_timeout_seconds": args.jeeves_foreground_timeout,
        "jeeves_acceptance_stop": args.jeeves_acceptance_stop,
        "repeats": args.repeats,
        "timeout_seconds": args.timeout,
        "tasks": tasks,
        "agents": per_agent,
    }


def markdown(report: dict) -> str:
    agents = list(report["agents"])
    lines = [
        f"# Cross-agent benchmark: {report['model']['model']}",
        "",
        f"{len(report['tasks'])} tasks, {report['repeats']} repeats each, {report['timeout_seconds']:.0f}s timeout per run.",
        "",
        "| Agent | Pass rate | Basic | Hard | Passed runs | Median time | Mean input tokens | Mean output tokens | Mean tool calls | Exits |",
        "|---|---|---|---|---|---|---|---|---|---|",
    ]
    if report.get("suite"):
        lines[2] = f"Suite: {report['suite']}. " + lines[2]
    if report.get("jeeves_acceptance_stop"):
        lines[2] += " Private workspace acceptance enabled for Jeeves."
    for agent in agents:
        a = report["agents"][agent]
        exits = ", ".join(f"{k} {v}" for k, v in a["exits"].items())
        lines.append(
            f"| {agent} | {a['pass_rate']:.0%} | {_rate(a, 'basic')} | {_rate(a, 'hard')} | {a['passed']}/{a['runs']} | {a['median_seconds']:.1f}s "
            f"| {a['mean_input_tokens']:.0f} | {a['mean_output_tokens']:.0f} | {a['mean_tool_calls']:.1f} | {exits} |"
        )
    if report.get("traces"):
        lines += ["", "## Model traces", "",
                  "Input tokens sum the provider's reported `prompt_tokens`, including cached input. "
                  "Usage coverage is the number of recorded requests with that field.", "",
                  analyze.markdown(report["traces"])]
    if report.get("quote_repairs"):
        lines += ["", "## Quote repair", "",
                  "Direct requests sent only to replace failed quotations. Usage is included in the overall totals above.", "",
                  analyze.markdown_quote_repairs(report["quote_repairs"])]
    lines += ["", "| Task | Level | " + " | ".join(agents) + " |", "|---|---|" + "---|" * len(agents)]
    for task in report["tasks"]:
        cells = []
        for agent in agents:
            rate = report["agents"][agent]["per_task"].get(task)
            cells.append("-" if rate is None else f"{rate:.0%}")
        lines.append(f"| {task} | {level(task)} | " + " | ".join(cells) + " |")
    return "\n".join(lines) + "\n"


def _rate(agent_report: dict, name: str) -> str:
    rate = agent_report["pass_rate_by_level"].get(name)
    return "-" if rate is None else f"{rate:.0%}"


if __name__ == "__main__":
    sys.exit(main())
