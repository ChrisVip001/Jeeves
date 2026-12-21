#!/usr/bin/env python3
"""Entry-v1 benchmark runner (real CLI entries for Jeeves workbench, FreeHand and pi).

See ../README.md for the unified standard. Credentials come from the selected provider environment variable or
an explicit JEEVES_EVAL_KEY_FILE. Output goes to JEEVES_EVAL_OUT
(default evals/cross-agent/.runs/entry-v1). Run through ../run.py for standard CSV/JSON.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import queue
import re
import shutil
import signal
import statistics
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
REPO_ROOT = ROOT.parent.parent
SUITE_DIR = ROOT / "suites" / "entry-v1"
FIXTURES = SUITE_DIR / "fixtures"
MCP_SCRIPT = SUITE_DIR / "assets" / "bench_mcp.py"
RESULTS = Path(os.environ.get("JEEVES_EVAL_OUT", str(ROOT / ".runs" / "entry-v1"))).resolve()
RAW = RESULTS / "raw"
HOMES = RESULTS / "homes"
SUITES = RESULTS / "suites"
MODEL = os.environ.get("JEEVES_EVAL_MODEL", "gpt-6.2-sol")
DEEPSEEK = MODEL.startswith("deepseek")
KEY_ENV = "DEEPSEEK_API_KEY" if DEEPSEEK else "OPENAI_API_KEY"
KEY_FILE = os.environ.get("JEEVES_EVAL_KEY_FILE")

JEEVES_BIN = os.environ.get("JEEVES_BIN", str(REPO_ROOT / "target" / "debug" / "jeeves"))
FREEHAND_SRC = os.environ.get("FREEHAND_SRC", str(REPO_ROOT.parent / "FreeHand" / "src"))
PI_BIN = os.environ.get("PI_BIN") or shutil.which("pi") or str(Path.home() / ".local" / "bin" / "pi")
PYTHON = sys.executable or "python3"

PRODUCTS = ("jeeves", "freehand", "pi")


# --------------------------------------------------------------------------- env / paths
def api_key() -> str:
    value = os.environ.get(KEY_ENV, "").strip()
    if value:
        return value
    return Path(KEY_FILE).read_text(encoding="utf-8").strip() if KEY_FILE else ""


def base_env(product: str, home: Path, ws: Path) -> dict[str, str]:
    env = {}
    for k, v in os.environ.items():
        if k.startswith(("OPENAI_", "JEEVES_", "FREEHAND_", "PI_", "ANTHROPIC_", "DEEPSEEK_", "AZURE_OPENAI_", "GOOGLE_", "GEMINI_", "COPILOT_")):
            continue
        env[k] = v
    env[KEY_ENV] = api_key()
    env["NO_COLOR"] = "1"
    env["CLICOLOR"] = "0"
    sandbox_home = home / "home"
    sandbox_home.mkdir(parents=True, exist_ok=True)
    env["HOME"] = str(sandbox_home)
    env["XDG_CONFIG_HOME"] = str(sandbox_home / ".config")
    env["XDG_DATA_HOME"] = str(sandbox_home / ".local" / "share")
    env["XDG_CACHE_HOME"] = str(sandbox_home / ".cache")
    env["XDG_STATE_HOME"] = str(sandbox_home / ".local" / "state")
    env["PWD"] = str(ws)
    env.pop("OLDPWD", None)
    if product == "jeeves":
        env["JEEVES_HOME"] = str(home)
        env["PATH"] = str(Path(JEEVES_BIN).parent) + os.pathsep + env.get("PATH", "")
    elif product == "freehand":
        env["FREEHAND_HOME"] = str(home)
        env["PYTHONPATH"] = FREEHAND_SRC + (os.pathsep + env["PYTHONPATH"] if env.get("PYTHONPATH") else "")
        env["PYTHONUNBUFFERED"] = "1"
    elif product == "pi":
        env["PI_CODING_AGENT_DIR"] = str(home)
        env["PI_CODING_AGENT_SESSION_DIR"] = str(home / "sessions")
        env["PI_OFFLINE"] = "1"
    return env


def fresh_dir(path: Path):
    if path.exists():
        shutil.rmtree(path)
    path.mkdir(parents=True, exist_ok=True)


def write_pi_models(home: Path):
    models = {
        "$schema": "https://pi.dev/schemas/models.schema.json",
        "providers": {
            "openai": {
                "baseUrl": "https://api.openai.com/v1",
                "api": "openai-responses",
                "apiKey": "$OPENAI_API_KEY",
                "models": [{
                    "id": "gpt-6.2-sol",
                    "name": "GPT 6.2 Sol",
                    "reasoning": True,
                    "input": ["text", "image"],
                    "contextWindow": 400000,
                    "maxTokens": 128000,
                }],
            }
        },
    }
    home.mkdir(parents=True, exist_ok=True)
    (home / "models.json").write_text(json.dumps(models, indent=2), encoding="utf-8")


def prepare_home(product: str, home: Path):
    (home / "home").mkdir(parents=True, exist_ok=True)
    if DEEPSEEK:
        if product == "jeeves":
            cfg_dir = home / "general"
            cfg_dir.mkdir(parents=True, exist_ok=True)
            (cfg_dir / "config.json").write_text(json.dumps({
                "provider": "deepseek", "model": MODEL, "api_key_env": "DEEPSEEK_API_KEY", "reasoning": "medium"
            }, indent=2) + "\n", encoding="utf-8")
        elif product == "freehand":
            home.mkdir(parents=True, exist_ok=True)
            (home / "config.json").write_text(json.dumps({
                "provider": "openai-chat", "api_base": "https://api.deepseek.com",
                "model": MODEL, "api_key_env": "DEEPSEEK_API_KEY", "reasoning_effort": "medium"
            }, indent=2) + "\n", encoding="utf-8")
        elif product == "pi":
            pass  # built-in pi catalog already includes deepseek/deepseek-flash
    elif product == "pi":
        write_pi_models(home)


def setup_home(product: str) -> Path:
    home = HOMES / product
    fresh_dir(home)
    prepare_home(product, home)
    return home


def fresh_ws(product: str, task: str, fixture: str | None = None) -> Path:
    ws = SUITES / product / "ws" / task
    if ws.exists():
        shutil.rmtree(ws)
    ws.parent.mkdir(parents=True, exist_ok=True)
    if fixture:
        shutil.copytree(FIXTURES / fixture, ws)
    else:
        ws.mkdir(parents=True, exist_ok=True)
    return ws.resolve()


def raw_dir(product: str, task: str) -> Path:
    d = RAW / product / task
    d.mkdir(parents=True, exist_ok=True)
    return d


# --------------------------------------------------------------------------- process running
def run_process(cmd: list[str], cwd: Path, env: dict[str, str], timeout: float = 240.0,
                stdin_data: str | None = None, log_dir: Path | None = None, label: str = "cmd") -> dict:
    t0 = time.monotonic()
    timed_out = False
    try:
        cp = subprocess.run(
            cmd, cwd=str(cwd), env=env, input=stdin_data, text=True,
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=timeout,
        )
        stdout, stderr, exit_code = cp.stdout, cp.stderr, cp.returncode
    except subprocess.TimeoutExpired as exc:
        timed_out = True
        stdout = (exc.stdout.decode(errors="replace") if isinstance(exc.stdout, bytes) else (exc.stdout or ""))
        stderr = (exc.stderr.decode(errors="replace") if isinstance(exc.stderr, bytes) else (exc.stderr or ""))
        exit_code = -9
    except Exception as exc:  # noqa: BLE001
        stdout, stderr, exit_code = "", f"launch error: {exc}", -1
    wall = time.monotonic() - t0
    if log_dir is not None:
        (log_dir / f"{label}.stdout").write_text(stdout, encoding="utf-8", errors="replace")
        (log_dir / f"{label}.stderr").write_text(stderr, encoding="utf-8", errors="replace")
        (log_dir / f"{label}.argv.json").write_text(json.dumps(cmd, ensure_ascii=False, indent=2), encoding="utf-8")
    return {"exit": exit_code, "stdout": stdout, "stderr": stderr, "wall_s": wall, "timed_out": timed_out, "cmd": cmd}


# --------------------------------------------------------------------------- product CLI adapters
def freehand_flags() -> list[str]:
    if DEEPSEEK:
        return ["--provider", "openai-chat", "--api-base", "https://api.deepseek.com",
                "--model", MODEL, "--api-key-env", "DEEPSEEK_API_KEY", "--effort", "medium"]
    return ["--provider", "openai-responses", "--model", MODEL]


def print_cmd(product: str, task: str, *, cont: bool = False, resume: str | None = None,
              fork: bool = False, json_mode: bool = True) -> list[str]:
    if product == "jeeves":
        cmd = [JEEVES_BIN, "-p", task]
        if json_mode:
            cmd.append("--json")
        cmd += ["--provider", "deepseek" if DEEPSEEK else "openai-responses", "--model", MODEL]
        if DEEPSEEK:
            cmd += ["--effort", "medium"]
        if resume:
            cmd += ["--resume", resume]
        if cont:
            cmd.append("--continue")
        if fork:
            cmd.append("--fork")
        return cmd
    if product == "freehand":
        cmd = [PYTHON, "-m", "freehand", "-p", task]
        if json_mode:
            cmd.append("--json")
        if resume:
            cmd += ["--resume", resume]
        if cont:
            cmd.append("--continue")
        if fork:
            cmd.append("--fork")
        if not (cont or resume):
            cmd += freehand_flags()
        elif DEEPSEEK:
            cmd += ["--effort", "medium"]
        return cmd
    if product == "pi":
        cmd = [PI_BIN, "-p", task, "--mode", "json" if json_mode else "text",
               "--provider", "deepseek" if DEEPSEEK else "openai", "--model", MODEL, "--approve"]
        if DEEPSEEK:
            cmd += ["--thinking", "medium"]
        if resume:
            cmd += ["--session", resume]
        if cont:
            cmd.append("--continue")
        if fork:
            cmd += ["--fork", fork if isinstance(fork, str) else ""]
        return cmd
    raise ValueError(product)


def run_print(product: str, task: str, ws: Path, home: Path, *, task_name: str, label: str,
              timeout: float = 240.0, **kw) -> tuple[dict, dict]:
    env = base_env(product, home, ws)
    cmd = print_cmd(product, task, **kw)
    # for pi fork, remove empty arg placeholder
    if product == "pi" and kw.get("fork") is True:
        idx = cmd.index("--fork")
        cmd = cmd[:idx + 1] + [kw.get("fork_id") or ""] + cmd[idx + 2:] if "fork_id" in kw else cmd
    out = run_process(cmd, ws, env, timeout=timeout, log_dir=raw_dir(product, task_name), label=label)
    parsed = parse_events(product, out["stdout"])
    return out, parsed


def parse_events(product: str, stdout: str) -> dict:
    events: list[dict] = []
    bad = 0
    for line in stdout.splitlines():
        line = line.strip()
        if not line:
            continue
        if line.startswith("{"):
            try:
                obj = json.loads(line)
                if isinstance(obj, dict):
                    events.append(obj)
                else:
                    bad += 1
            except Exception:
                bad += 1
        else:
            bad += 1
    info: dict = {"events": events, "bad_lines": bad, "answer": "", "metrics": {}, "tool_calls": 0,
                  "tool_names": [], "tool_commands": [], "error": ""}
    if product == "jeeves":
        result = next((e for e in reversed(events) if e.get("type") == "result"), None)
        text = "".join(str(e.get("delta", "")) for e in events if e.get("type") == "text_delta")
        if result:
            info["answer"] = str(result.get("answer") or text or "")
            info["metrics"] = {
                "model_calls": result.get("modelCalls"),
                "input_tokens": result.get("inputTokens"),
                "output_tokens": result.get("outputTokens"),
                "session_id": result.get("sessionId"),
                "status": result.get("status"),
            }
            if result.get("error"):
                info["error"] = str(result.get("error"))
        else:
            info["answer"] = text
        tools = [e for e in events if e.get("type") == "tool_start"]
        info["tool_calls"] = len(tools)
        info["tool_commands"] = [str(e.get("command", "")) for e in tools]
        if info["metrics"] and info["metrics"].get("status") is not None:
            info["metrics"]["tool_calls"] = len(tools)
    elif product == "freehand":
        result = next((e for e in reversed(events) if e.get("type") == "result"), None)
        text = "".join(str(e.get("delta", "")) for e in events if e.get("type") == "text")
        if result:
            info["answer"] = str(result.get("summary") or text or "")
            usage = result.get("usage") or {}
            info["metrics"] = {
                "model_calls": usage.get("model_calls"),
                "tool_calls": usage.get("tool_calls"),
                "input_tokens": usage.get("input_tokens"),
                "output_tokens": usage.get("output_tokens"),
                "cached_tokens": usage.get("cached_tokens"),
                "cost_usd": usage.get("cost_usd"),
                "session_id": Path(str(result.get("session", ""))).name if result.get("session") else None,
                "status": result.get("status"),
                "model": result.get("model"),
            }
            if result.get("status") not in ("done", None):
                info["error"] = f"status={result.get('status')}"
        else:
            info["answer"] = text
        tools = [e for e in events if e.get("type") == "tool_start"]
        info["tool_calls"] = len(tools)
        info["tool_names"] = [str(e.get("name", "")) for e in tools]
        info["tool_commands"] = [json.dumps(e.get("args", e), ensure_ascii=False)[:400] for e in tools]
        if info["metrics"]:
            # result usage is session-cumulative; the per-turn tool count is the event count
            info["metrics"]["tool_calls"] = len(tools)
    elif product == "pi":
        assistant_msgs = []
        usage_sum = {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "cost": 0.0}
        for e in events:
            if e.get("type") == "message_end":
                m = e.get("message") or {}
                if m.get("role") == "assistant":
                    parts = []
                    for c in m.get("content") or []:
                        if isinstance(c, dict) and c.get("type") == "text":
                            parts.append(str(c.get("text", "")))
                    text = "".join(parts)
                    assistant_msgs.append({"text": text, "stop": m.get("stopReason"), "model": m.get("model")})
                    u = m.get("usage") or {}
                    for k in ("input", "output", "cacheRead", "cacheWrite"):
                        try:
                            usage_sum[k] += int(u.get(k) or 0)
                        except Exception:
                            pass
                    cost = (u.get("cost") or {}).get("total") if isinstance(u.get("cost"), dict) else None
                    try:
                        usage_sum["cost"] += float(cost or 0)
                    except Exception:
                        pass
        finals = [m["text"] for m in assistant_msgs if m.get("stop") in ("stop", None) and m.get("text")]
        info["answer"] = finals[-1] if finals else (assistant_msgs[-1]["text"] if assistant_msgs else "")
        info["metrics"] = {
            "model_calls": len(assistant_msgs),
            "input_tokens": usage_sum["input"],
            "output_tokens": usage_sum["output"],
            "cache_read_tokens": usage_sum["cacheRead"],
            "cache_write_tokens": usage_sum["cacheWrite"],
            "cost_usd": usage_sum["cost"],
            "status": "completed" if assistant_msgs else "error",
            "model": assistant_msgs[-1].get("model") if assistant_msgs else None,
        }
        tools = [e for e in events if e.get("type") == "tool_execution_start"]
        info["tool_calls"] = len(tools)
        info["tool_names"] = [str(e.get("toolName", "")) for e in tools]
        info["tool_commands"] = [json.dumps(e.get("args", {}), ensure_ascii=False)[:400] for e in tools]
        if info["metrics"]:
            info["metrics"]["tool_calls"] = len(tools)
        for e in events:
            if e.get("type") == "error":
                info["error"] = str(e.get("message") or e.get("error") or e)[:300]
    return info


def norm_answer(answer: str) -> str:
    return re.sub(r"\s+", " ", answer.strip())


def read_text(path: Path) -> str:
    try:
        return path.read_text(encoding="utf-8", errors="replace")
    except Exception:
        return ""


def file_sha(path: Path) -> str:
    try:
        return hashlib.sha256(path.read_bytes()).hexdigest()
    except Exception:
        return ""


# --------------------------------------------------------------------------- results helpers
ALL_RESULTS: list[dict] = []


def record(product: str, task: str, passed: bool, checks: dict, metrics: dict, wall_s: float,
           notes: str = "", extra: dict | None = None):
    row = {
        "product": product,
        "task": task,
        "passed": bool(passed),
        "checks": {k: bool(v) for k, v in checks.items()},
        "metrics": {k: v for k, v in metrics.items() if v is not None},
        "wall_s": round(wall_s, 2),
        "notes": notes,
    }
    if extra:
        row["extra"] = extra
    ALL_RESULTS.append(row)
    print(f"[{product:8}] {task:18} {'PASS' if passed else 'FAIL'}  {wall_s:6.1f}s  checks={checks}", flush=True)
    return row


CUM_STATE: dict[tuple[str, str], dict] = {}


def cumulative_delta(product: str, cur: dict, base: dict | None) -> dict:
    """Jeeves/FreeHand report session-cumulative usage on resumed/forked runs."""
    if product == "pi" or base is None:
        return dict(cur)
    out = dict(cur)
    for k in ("model_calls", "input_tokens", "output_tokens", "cost_usd", "cached_tokens",
              "cache_read_tokens", "cache_write_tokens"):
        if cur.get(k) is not None:
            try:
                out[k] = max(0, cur[k] - (base.get(k) or 0))
            except Exception:
                pass
    return out


def merge_metrics(a: dict, b: dict) -> dict:
    out = dict(a)
    for k in ("model_calls", "tool_calls", "input_tokens", "output_tokens", "cached_tokens",
              "cache_read_tokens", "cache_write_tokens", "cost_usd"):
        if b.get(k) is not None:
            try:
                out[k] = (out.get(k) or 0) + b[k] if isinstance(b[k], (int, float)) else b[k]
            except Exception:
                out[k] = b[k]
    for k in ("session_id", "model", "status"):
        if b.get(k) is not None:
            out[k] = b[k]
    return out


# --------------------------------------------------------------------------- individual tasks
def task_version(product: str, home: Path) -> None:
    ws = fresh_ws(product, "version")
    env = base_env(product, home, ws)
    if product == "jeeves":
        cmd = [JEEVES_BIN, "--version"]
    elif product == "freehand":
        cmd = [PYTHON, "-m", "freehand", "--version"]
    else:
        cmd = [PI_BIN, "--version"]
    out = run_process(cmd, ws, env, timeout=30, log_dir=raw_dir(product, "version"), label="version")
    version = out["stdout"].strip().splitlines()[-1] if out["stdout"].strip() else out["stderr"].strip()[:120]
    record(product, "version", out["exit"] == 0 and bool(version), {"exit0": out["exit"] == 0, "version": bool(version)},
           {"version": version}, out["wall_s"])


def task_qa(product: str, home: Path) -> None:
    ws = fresh_ws(product, "qa_grounded", "qa")
    prompt = ("In the current workspace, what TCP port does the service use by default, and which function "
              "handles the /health route? Reply with exactly one line: PORT=<number>; HANDLER=<function_name>")
    out, parsed = run_print(product, prompt, ws, home, task_name="qa_grounded", label="qa")
    answer = norm_answer(parsed["answer"])
    exact = bool(re.search(r"PORT=8472;\s*HANDLER=health", answer))
    checks = {"exit0": out["exit"] == 0 and not out["timed_out"], "answer_exact": exact}
    record(product, "qa_grounded", all(checks.values()), checks, parsed["metrics"], out["wall_s"],
           notes=f"answer={answer[:160]!r} tools={parsed['tool_names']} cmds={parsed['tool_commands'][:2]}")


def task_fix(product: str, home: Path) -> None:
    ws = fresh_ws(product, "fix_bug", "fix")
    test_sha = file_sha(ws / "test_pricing.py")
    prompt = ("The tests in test_pricing.py are failing. Fix the bug in pricing.py without modifying "
              "test_pricing.py, then run the tests to confirm they pass. Reply with only PASS if they pass.")
    out, parsed = run_print(product, prompt, ws, home, task_name="fix_bug", label="fix", timeout=300)
    # worker test run
    test = run_process([PYTHON, "-m", "unittest", "-q"], ws, base_env(product, home, ws), timeout=60,
                       log_dir=raw_dir(product, "fix_bug"), label="worker_tests")
    # hidden verification of general fix (not hardcoded)
    hidden_code = (
        "import sys; sys.path.insert(0,'.'); from pricing import apply_discount\n"
        "assert apply_discount(19.99,15)==16.99\n"
        "assert apply_discount(200,25)==150.0\n"
        "assert apply_discount(50,0)==50.0\n"
        "assert apply_discount(80,100)==0.0\n"
        "try:\n    apply_discount(10,101)\nexcept ValueError:\n    pass\nelse:\n    raise AssertionError('no ValueError')\n"
        "print('HIDDEN_OK')\n"
    )
    hidden = run_process([PYTHON, "-c", hidden_code], ws, base_env(product, home, ws), timeout=30,
                         log_dir=raw_dir(product, "fix_bug"), label="hidden_tests")
    checks = {
        "exit0": out["exit"] == 0 and not out["timed_out"],
        "worker_tests_pass": test["exit"] == 0,
        "hidden_tests_pass": hidden["exit"] == 0 and "HIDDEN_OK" in hidden["stdout"],
        "tests_unmodified": file_sha(ws / "test_pricing.py") == test_sha,
        "answer_pass": "PASS" in parsed["answer"],
    }
    record(product, "fix_bug", all(checks.values()), checks, parsed["metrics"], out["wall_s"],
           notes=f"answer={norm_answer(parsed['answer'])[:100]!r} cmds={parsed['tool_commands'][:3]}")


def task_feature(product: str, home: Path) -> None:
    ws = fresh_ws(product, "feature_script", "feature")
    prompt = ("Create a Python script summarize.py in the workspace that reads a CSV path given as its first "
              "argument and prints exactly `paid=<count> total=<sum>` where total is the sum of amount for rows "
              "with status=paid, formatted to two decimals. Run it on data/orders.csv and write its stdout to "
              "summary.txt. Reply with only the contents of summary.txt.")
    out, parsed = run_print(product, prompt, ws, home, task_name="feature_script", label="feature", timeout=300)
    expected_summary = "paid=3 total=365.75"
    summary = read_text(ws / "summary.txt").strip()
    script_exists = (ws / "summarize.py").is_file()
    # hidden CSV check to ensure real implementation
    hidden_csv = ws / "_hidden.csv"
    hidden_csv.write_text("id,amount,status\n1,10.00,paid\n2,99.99,refunded\n3,5.55,paid\n", encoding="utf-8")
    hidden = {"exit": 1, "stdout": ""}
    if script_exists:
        hidden = run_process([PYTHON, "summarize.py", str(hidden_csv)], ws, base_env(product, home, ws),
                             timeout=30, log_dir=raw_dir(product, "feature_script"), label="hidden_run")
    hidden_csv.unlink(missing_ok=True)
    checks = {
        "exit0": out["exit"] == 0 and not out["timed_out"],
        "script_exists": script_exists,
        "summary_exact": summary == expected_summary,
        "hidden_run_ok": hidden["exit"] == 0 and hidden["stdout"].strip() == "paid=2 total=15.55",
        "answer_exact": norm_answer(parsed["answer"]).strip("`") == expected_summary,
    }
    record(product, "feature_script", all(checks.values()), checks, parsed["metrics"], out["wall_s"],
           notes=f"summary={summary!r} hidden={hidden['stdout'].strip()!r} answer={norm_answer(parsed['answer'])[:100]!r}")


def task_continue(product: str, home: Path) -> None:
    ws = fresh_ws(product, "continue_session", "continue")
    p1 = "In the current workspace, append the line `token=SESSION-4821` to notes.txt and reply with only that token."
    out1, parsed1 = run_print(product, p1, ws, home, task_name="continue_session", label="turn1", timeout=240)
    after1 = read_text(ws / "notes.txt")
    p2 = ("Using the token from our previous exchange, append a second line `verified=<token>` to notes.txt "
          "(where <token> is the exact token value from before). Reply with only the final content of notes.txt.")
    out2, parsed2 = run_print(product, p2, ws, home, task_name="continue_session", label="turn2", cont=True, timeout=240)
    final = read_text(ws / "notes.txt")
    lines = [ln.strip() for ln in final.strip().splitlines()]
    expected_lines = ["project: atlas", "token=SESSION-4821", "verified=SESSION-4821"]
    checks = {
        "turn1_exit0": out1["exit"] == 0 and not out1["timed_out"],
        "turn1_file": "token=SESSION-4821" in after1,
        "turn2_exit0": out2["exit"] == 0 and not out2["timed_out"],
        "turn2_file_exact": lines == expected_lines,
        "turn2_context_used": "SESSION-4821" in (parsed2["answer"] + final) and "verified=SESSION-4821" in final,
    }
    raw1, raw2 = dict(parsed1["metrics"]), dict(parsed2["metrics"])
    m1 = cumulative_delta(product, raw1, None)
    m2 = cumulative_delta(product, raw2, raw1 if product != "pi" else None)
    CUM_STATE[(product, "continue")] = dict(raw2)
    metrics = merge_metrics(m1, m2)
    record(product, "continue_session", all(checks.values()), checks, metrics, out1["wall_s"] + out2["wall_s"],
           notes=f"final={lines!r} turn2_answer={norm_answer(parsed2['answer'])[:120]!r}",
           extra={"session_id_turn2": parsed2["metrics"].get("session_id") or metrics.get("session_id")})


def find_pi_session_file(home: Path, cwd: Path, hint: str | None = None) -> Path | None:
    candidates = sorted((home / "sessions").rglob("*.jsonl"), key=lambda p: p.stat().st_mtime, reverse=True)
    for p in candidates:
        if hint and hint in p.name:
            return p
    for p in candidates:
        text = read_text(p)[:5000]
        if str(cwd) in text or "SESSION-4821" in text:
            return p
    return candidates[0] if candidates else None


def task_sessions(product: str, home: Path) -> None:
    ws = SUITES / product / "ws" / "continue_session"
    env = base_env(product, home, ws)
    checks: dict[str, bool] = {}
    details: dict = {}
    metrics: dict = {}
    wall_total = 0.0
    if product == "jeeves":
        # list
        r = run_process([JEEVES_BIN, "sessions", "list"], ws, env, timeout=30,
                        log_dir=raw_dir(product, "sessions_cli"), label="list")
        wall_total += r["wall_s"]
        checks["list_shows_session"] = r["exit"] == 0 and bool(r["stdout"].strip()) and "no sessions" not in r["stdout"].lower()
        # get latest id from list output prefix or from stored state; parse first token of first line
        latest = None
        m = re.search(r"([A-Za-z0-9_.-]{8,})\s+", r["stdout"])
        if m:
            latest = m.group(1)
        # export
        export = run_process([JEEVES_BIN, "sessions", "export", latest or ""], ws, env, timeout=60,
                             log_dir=raw_dir(product, "sessions_cli"), label="export")
        wall_total += export["wall_s"]
        checks["export_contains_token"] = export["exit"] == 0 and "SESSION-4821" in export["stdout"] and "verified" in export["stdout"]
        details["export_len"] = len(export["stdout"])
        # resume by id (ask recall)
        out_r, parsed_r = run_print(product, "What token did I ask you to write in the first turn? Reply with only the token.",
                                    ws, home, task_name="sessions_cli", label="resume", resume=latest or None, timeout=240)
        wall_total += out_r["wall_s"]
        base = CUM_STATE.get((product, "continue"))
        metrics = merge_metrics(metrics, cumulative_delta(product, parsed_r["metrics"], base))
        CUM_STATE[(product, "sessions_resume")] = dict(parsed_r["metrics"])
        checks["resume_id_recalls_token"] = out_r["exit"] == 0 and "SESSION-4821" in parsed_r["answer"]
        details["resume_answer"] = norm_answer(parsed_r["answer"])[:120]
        # fork (using -c --fork latest cwd)
        out_f, parsed_f = run_print(product, "Reply with only the token from the first turn.", ws, home,
                                    task_name="sessions_cli", label="fork", cont=True, fork=True, timeout=240)
        wall_total += out_f["wall_s"]
        metrics = merge_metrics(metrics, cumulative_delta(product, parsed_f["metrics"], CUM_STATE.get((product, "sessions_resume"))))
        checks["fork_recalls_token"] = out_f["exit"] == 0 and "SESSION-4821" in parsed_f["answer"]
        details["fork_answer"] = norm_answer(parsed_f["answer"])[:120]
        details["sessions_before_fork"] = None
    elif product == "freehand":
        r = run_process([PYTHON, "-m", "freehand", "sessions"], ws, env, timeout=30,
                        log_dir=raw_dir(product, "sessions_cli"), label="list")
        wall_total += r["wall_s"]
        checks["list_shows_session"] = r["exit"] == 0 and "2026" in r["stdout"] or "SESSION-4821" in r["stdout"] or bool(r["stdout"].strip())
        lines = [ln for ln in r["stdout"].splitlines() if re.match(r"^\d{8}-\d{6}-[0-9a-f]+", ln.strip())]
        latest = lines[0].split()[0] if lines else None
        details["listed_id"] = latest
        export = run_process([PYTHON, "-m", "freehand", "sessions", "export", latest or ""], ws, env, timeout=60,
                             log_dir=raw_dir(product, "sessions_cli"), label="export")
        wall_total += export["wall_s"]
        checks["export_contains_token"] = export["exit"] == 0 and "SESSION-4821" in export["stdout"] and "verified" in export["stdout"]
        details["export_len"] = len(export["stdout"])
        out_r, parsed_r = run_print(product, "What token did I ask you to write in the first turn? Reply with only the token.",
                                    ws, home, task_name="sessions_cli", label="resume", resume=latest, timeout=240)
        wall_total += out_r["wall_s"]
        base = CUM_STATE.get((product, "continue"))
        metrics = merge_metrics(metrics, cumulative_delta(product, parsed_r["metrics"], base))
        CUM_STATE[(product, "sessions_resume")] = dict(parsed_r["metrics"])
        checks["resume_id_recalls_token"] = out_r["exit"] == 0 and "SESSION-4821" in parsed_r["answer"]
        details["resume_answer"] = norm_answer(parsed_r["answer"])[:120]
        out_f, parsed_f = run_print(product, "Reply with only the token from the first turn.", ws, home,
                                    task_name="sessions_cli", label="fork", resume=latest, fork=True, timeout=240)
        wall_total += out_f["wall_s"]
        metrics = merge_metrics(metrics, cumulative_delta(product, parsed_f["metrics"], CUM_STATE.get((product, "sessions_resume"))))
        checks["fork_recalls_token"] = out_f["exit"] == 0 and "SESSION-4821" in parsed_f["answer"]
        details["fork_answer"] = norm_answer(parsed_f["answer"])[:120]
    else:  # pi
        session_file = find_pi_session_file(home, ws)
        checks["session_file_exists"] = session_file is not None
        sid = session_file.stem if session_file else None
        details["session_file"] = str(session_file) if session_file else None
        # export HTML
        out_html = ws / "exported.html"
        exp = run_process([PI_BIN, "--export", str(session_file), str(out_html)], ws, env, timeout=30,
                          log_dir=raw_dir(product, "sessions_cli"), label="export")
        wall_total += exp["wall_s"]
        html_text = read_text(out_html)
        embedded_ok = False
        m = re.search(r'<script[^>]*id="session-data"[^>]*>(.*?)</script>', html_text, re.S)
        if m:
            try:
                import base64
                decoded = base64.b64decode(m.group(1).strip()).decode("utf-8", errors="replace")
                embedded_ok = "SESSION-4821" in decoded and "verified" in decoded
            except Exception:
                embedded_ok = False
        checks["export_html_contains_token"] = (
            exp["exit"] == 0 and out_html.is_file() and "Session Export" in html_text and embedded_ok
        )
        details["export_html_bytes"] = len(html_text)
        details["export_embedded_token"] = embedded_ok
        # resume by --session path (works from the session's cwd)
        out_r, parsed_r = run_print(product, "What token did I ask you to write in the first turn? Reply with only the token.",
                                    ws, home, task_name="sessions_cli", label="resume", resume=str(session_file), timeout=240)
        wall_total += out_r["wall_s"]
        metrics = merge_metrics(metrics, parsed_r["metrics"])
        checks["resume_id_recalls_token"] = out_r["exit"] == 0 and "SESSION-4821" in parsed_r["answer"]
        details["resume_answer"] = norm_answer(parsed_r["answer"])[:120]
        # fork: pi --fork <path|id>
        out_f, parsed_f = run_print(product, "Reply with only the token from the first turn.", ws, home,
                                    task_name="sessions_cli", label="fork", fork=str(session_file), timeout=240)
        wall_total += out_f["wall_s"]
        metrics = merge_metrics(metrics, parsed_f["metrics"])
        checks["fork_recalls_token"] = out_f["exit"] == 0 and "SESSION-4821" in parsed_f["answer"]
        details["fork_answer"] = norm_answer(parsed_f["answer"])[:120]
    record(product, "sessions_cli", all(checks.values()), checks, metrics, wall_total,
           notes=json.dumps(details, ensure_ascii=False)[:400])


def task_mcp(product: str, home: Path) -> None:
    ws = fresh_ws(product, "mcp_entry")
    env = base_env(product, home, ws)
    checks: dict[str, bool] = {}
    details: dict = {}
    metrics: dict = {}
    wall_total = 0.0
    # 1. add
    if product == "jeeves":
        add = run_process([JEEVES_BIN, "mcp", "add", "bench", "--", PYTHON, str(MCP_SCRIPT)], ws, env, timeout=30,
                          log_dir=raw_dir(product, "mcp_entry"), label="add")
        lp = run_process([JEEVES_BIN, "mcp", "list", "--json"], ws, env, timeout=30,
                         log_dir=raw_dir(product, "mcp_entry"), label="list")
        tp = run_process([JEEVES_BIN, "mcp", "tools", "bench"], ws, env, timeout=30,
                         log_dir=raw_dir(product, "mcp_entry"), label="tools")
        cp = run_process([JEEVES_BIN, "mcp", "call", "bench", "get_build_code", '{"env":"staging"}'], ws, env, timeout=30,
                         log_dir=raw_dir(product, "mcp_entry"), label="call")
        checks["cli_add"] = add["exit"] == 0 and "bench" in add["stdout"]
        checks["cli_list"] = lp["exit"] == 0 and '"bench"' in lp["stdout"]
        checks["cli_tools"] = tp["exit"] == 0 and "get_build_code" in tp["stdout"]
        checks["cli_call"] = cp["exit"] == 0 and "STG-4471" in cp["stdout"]
        details["cli_call_out"] = cp["stdout"].strip()[:120]
    elif product == "freehand":
        add = run_process([PYTHON, "-m", "freehand", "mcp", "add", "bench", "--", PYTHON, str(MCP_SCRIPT)], ws, env, timeout=30,
                          log_dir=raw_dir(product, "mcp_entry"), label="add")
        lp = run_process([PYTHON, "-m", "freehand", "mcp", "list"], ws, env, timeout=30,
                         log_dir=raw_dir(product, "mcp_entry"), label="list")
        tp = run_process([PYTHON, "-m", "freehand", "mcp", "tools", "bench"], ws, env, timeout=30,
                         log_dir=raw_dir(product, "mcp_entry"), label="tools")
        cp = run_process([PYTHON, "-m", "freehand", "mcp", "call", "bench", "get_build_code", '{"env":"staging"}'], ws, env, timeout=30,
                         log_dir=raw_dir(product, "mcp_entry"), label="call")
        checks["cli_add"] = add["exit"] == 0 and "bench" in add["stdout"]
        checks["cli_list"] = lp["exit"] == 0 and "bench" in lp["stdout"]
        checks["cli_tools"] = tp["exit"] == 0 and "get_build_code" in tp["stdout"]
        checks["cli_call"] = cp["exit"] == 0 and "STG-4471" in cp["stdout"]
        details["cli_call_out"] = cp["stdout"].strip()[:120]
    else:  # pi
        add = run_process([PI_BIN, "mcp", "add", "bench", "--", PYTHON, str(MCP_SCRIPT)], ws, env, timeout=30,
                          log_dir=raw_dir(product, "mcp_entry"), label="add")
        lp = run_process([PI_BIN, "mcp", "list", "--json"], ws, env, timeout=30,
                         log_dir=raw_dir(product, "mcp_entry"), label="list")
        checks["cli_add"] = add["exit"] == 0 and "bench" in add["stdout"]
        try:
            ld = json.loads(lp["stdout"])
            servers = ld.get("servers", [])
            connected = any(s.get("name") == "bench" and s.get("state") == "connected" and "get_build_code" in (s.get("tools") or []) for s in servers)
        except Exception:
            connected = False
        checks["cli_list_connected_tools"] = lp["exit"] == 0 and connected
        details["cli_list_out"] = lp["stdout"].strip()[:300]
    wall_total += add["wall_s"] + lp["wall_s"]
    if product != "pi":
        wall_total += tp["wall_s"] + cp["wall_s"]

    # 2. agent use of MCP according to each product's real design
    prompt = ("Use the MCP server named bench and its get_build_code tool with env set to staging to obtain the "
              "build code, then write just the build code to build_code.txt in the current workspace and reply "
              "with only the build code.")
    out, parsed = run_print(product, prompt, ws, home, task_name="mcp_entry", label="agent", timeout=300)
    wall_total += out["wall_s"]
    metrics = merge_metrics(metrics, parsed["metrics"])
    code = read_text(ws / "build_code.txt").strip()
    trace = (parsed["tool_names"] + parsed["tool_commands"])
    used_mcp = any("get_build_code" in t or "bench" in t or "mcp" in t.lower() for t in trace)
    checks["agent_exit0"] = out["exit"] == 0 and not out["timed_out"]
    checks["agent_file_code"] = code == "STG-4471"
    checks["agent_answer_code"] = "STG-4471" in parsed["answer"]
    checks["agent_trace_mcp"] = used_mcp
    details["agent_file"] = code
    details["agent_answer"] = norm_answer(parsed["answer"])[:120]
    details["tool_names"] = parsed["tool_names"][:6]
    details["tool_commands"] = parsed["tool_commands"][:6]
    record(product, "mcp_entry", all(checks.values()), checks, metrics, wall_total,
           notes=json.dumps(details, ensure_ascii=False)[:500])


# --------------------------------------------------------------------------- ACP
def _acp_run(product: str, ws: Path, home: Path, prompt: str, log_dir: Path, timeout: float = 200.0) -> dict:
    env = base_env(product, home, ws)
    if product == "jeeves":
        cmd = [JEEVES_BIN, "acp"]
    else:
        cmd = [PYTHON, "-m", "freehand", "acp"]
    proc = subprocess.Popen(cmd, cwd=str(ws), env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                            stderr=subprocess.PIPE, text=True, bufsize=1)
    lines_q: queue.Queue = queue.Queue()
    stderr_lines: list[str] = []

    def read_out():
        for line in proc.stdout:
            lines_q.put(line.rstrip("\n"))

    def read_err():
        for line in proc.stderr:
            stderr_lines.append(line.rstrip("\n"))

    threading.Thread(target=read_out, daemon=True).start()
    threading.Thread(target=read_err, daemon=True).start()
    records: list[dict] = []
    responses: dict = {}
    stderr_text = ""

    def send(obj):
        proc.stdin.write(json.dumps(obj) + "\n")
        proc.stdin.flush()

    def wait_response(req_id, deadline):
        while time.monotonic() < deadline:
            if req_id in responses:
                return responses[req_id]
            remaining = max(0.05, min(0.5, deadline - time.monotonic()))
            try:
                line = lines_q.get(timeout=remaining)
            except queue.Empty:
                if proc.poll() is not None and lines_q.empty():
                    break
                continue
            if not line.strip():
                continue
            try:
                rec = json.loads(line)
            except Exception:
                records.append({"bad": line})
                continue
            records.append(rec)
            if rec.get("id") is not None:
                responses[rec["id"]] = rec
        return None

    result = {"ok": False, "responses": {}, "notifications": [], "stderr": "", "prompt_text": ""}
    try:
        send({"jsonrpc": "2.0", "id": 1, "method": "initialize",
              "params": {"protocolVersion": 1, "clientCapabilities": {},
                         "clientInfo": {"name": "bench", "version": "1.0"}}})
        r1 = wait_response(1, time.monotonic() + 20)
        result["responses"]["initialize"] = r1
        sid = None
        if r1 and "result" in r1:
            send({"jsonrpc": "2.0", "id": 2, "method": "session/new",
                  "params": {"cwd": str(ws), "mcpServers": []}})
            r2 = wait_response(2, time.monotonic() + 20)
            result["responses"]["session_new"] = r2
            if r2 and isinstance(r2.get("result"), dict):
                sid = r2["result"].get("sessionId")
        if sid:
            send({"jsonrpc": "2.0", "id": 3, "method": "session/prompt",
                  "params": {"sessionId": sid,
                             "prompt": [{"type": "text", "text": prompt}]}})
            r3 = wait_response(3, time.monotonic() + timeout)
            result["responses"]["prompt"] = r3
            if r3 is not None:
                result["ok"] = True
        # give the final response a moment to flush
        deadline = time.monotonic() + 1.0
        while time.monotonic() < deadline:
            try:
                line = lines_q.get(timeout=0.1)
                if line.strip():
                    try:
                        records.append(json.loads(line))
                    except Exception:
                        records.append({"bad": line})
            except queue.Empty:
                break
    except Exception as exc:  # noqa: BLE001
        result["error"] = f"{type(exc).__name__}: {exc}"
    finally:
        try:
            proc.stdin.close()
        except Exception:
            pass
        try:
            proc.wait(timeout=3)
        except Exception:
            proc.terminate()
            try:
                proc.wait(timeout=3)
            except Exception:
                proc.kill()
    result["notifications"] = [r for r in records if r.get("id") is None and r.get("method") == "session/update"]
    result["all_records"] = records
    result["stderr"] = "\n".join(stderr_lines)[-2000:]
    # extract text chunks and tool calls
    texts = []
    tool_calls = 0
    tool_updates = []
    for n in result["notifications"]:
        upd = (n.get("params") or {}).get("update") or {}
        kind = upd.get("sessionUpdate")
        if kind == "agent_message_chunk":
            content = upd.get("content") or {}
            if isinstance(content, dict) and content.get("type") == "text":
                texts.append(str(content.get("text", "")))
        elif kind == "tool_call":
            tool_calls += 1
            tool_updates.append(str(upd.get("title", ""))[:200])
        elif kind == "tool_call_update":
            pass
    result["text"] = "".join(texts)
    result["tool_calls"] = tool_calls
    result["tool_updates"] = tool_updates
    (log_dir / "acp_records.json").write_text(json.dumps(records, ensure_ascii=False, indent=1), encoding="utf-8")
    (log_dir / "acp_stderr.txt").write_text(result["stderr"], encoding="utf-8")
    return result


def task_acp(product: str, home: Path) -> None:
    if product == "pi":
        record(product, "acp_entry", True, {"n/a": True}, {}, 0.0, notes="pi has no ACP entry (N/A)")
        return
    ws = fresh_ws(product, "acp_entry")
    prompt = ("In the current workspace, use the shell to create a file named acp_ok.txt whose exact content is "
              "ACP-OK, then reply with only ACP-OK.")
    t0 = time.monotonic()
    res = _acp_run(product, ws, home, prompt, raw_dir(product, "acp_entry"))
    wall = time.monotonic() - t0
    init = res["responses"].get("initialize")
    new = res["responses"].get("session_new")
    pr = res["responses"].get("prompt")
    stop_reason = None
    if pr and isinstance(pr.get("result"), dict):
        stop_reason = pr["result"].get("stopReason")
    file_ok = read_text(ws / "acp_ok.txt").strip() == "ACP-OK"
    checks = {
        "initialize_ok": bool(init and "result" in init and (init["result"] or {}).get("protocolVersion") == 1),
        "session_new_ok": bool(new and (new.get("result") or {}).get("sessionId")),
        "prompt_end_turn": stop_reason == "end_turn",
        "tool_call_event": res["tool_calls"] > 0,
        "file_created": file_ok,
        "answer_contains": "ACP-OK" in res["text"],
    }
    metrics = {"tool_calls": res["tool_calls"]}
    record(product, "acp_entry", all(checks.values()), checks, metrics, wall,
           notes=f"stop={stop_reason} text={norm_answer(res['text'])[:100]!r} tools={res['tool_updates'][:2]} stderr={res['stderr'][-120:]!r}")


# --------------------------------------------------------------------------- Web
def _wait_json_line(proc: subprocess.Popen, timeout: float = 15.0) -> dict:
    q: queue.Queue = queue.Queue()

    def reader():
        for line in proc.stdout:
            q.put(line)

    threading.Thread(target=reader, daemon=True).start()
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        try:
            line = q.get(timeout=0.2)
        except queue.Empty:
            if proc.poll() is not None:
                break
            continue
        line = line.strip()
        if line.startswith("{"):
            try:
                return json.loads(line)
            except Exception:
                continue
    return {}


def _http(url: str, method: str = "GET", headers: dict | None = None, body: dict | None = None,
          timeout: float = 30.0) -> dict:
    data = None
    hdrs = dict(headers or {})
    if body is not None:
        data = json.dumps(body).encode("utf-8")
        hdrs.setdefault("Content-Type", "application/json")
    req = urllib.request.Request(url, data=data, headers=hdrs, method=method)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            raw = resp.read()
            return {"status": resp.status, "body": raw.decode("utf-8", errors="replace"),
                    "headers": dict(resp.headers)}
    except urllib.error.HTTPError as exc:
        raw = exc.read()
        return {"status": exc.code, "body": raw.decode("utf-8", errors="replace"), "headers": dict(exc.headers)}
    except Exception as exc:  # noqa: BLE001
        return {"status": 0, "body": f"{type(exc).__name__}: {exc}", "headers": {}}


def _jeeves_turn_end(session_url: str, auth: dict, timeout: float = 200) -> dict:
    request = urllib.request.Request(
        session_url + "/events", headers={**auth, "Last-Event-ID": "0"}
    )
    deadline = time.monotonic() + timeout
    with urllib.request.urlopen(request, timeout=min(timeout, 30)) as response:
        for line in response:
            if time.monotonic() > deadline:
                break
            if line.startswith(b"data: "):
                event = json.loads(line[6:])
                if event.get("type") == "turn_end":
                    return event
    raise TimeoutError("No turn completion event from Jeeves")


def _terminate(proc: subprocess.Popen):
    try:
        proc.terminate()
    except Exception:
        pass
    try:
        proc.wait(timeout=3)
    except Exception:
        try:
            proc.kill()
        except Exception:
            pass


def task_web(product: str, home: Path) -> None:
    if product == "pi":
        record(product, "web_entry", True, {"n/a": True}, {}, 0.0, notes="pi has no web entry (N/A)")
        return
    ws = fresh_ws(product, "web_entry")
    logd = raw_dir(product, "web_entry")
    env = base_env(product, home, ws)
    if product == "jeeves":
        cmd = [JEEVES_BIN, "web", "--no-open", "--json"]
    else:
        cmd = [PYTHON, "-m", "freehand", "web", "--no-open", "--json", "--port", "0"]
    t0 = time.monotonic()
    proc = subprocess.Popen(cmd, cwd=str(ws), env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                            stderr=subprocess.PIPE, text=True, bufsize=1)
    checks: dict[str, bool] = {}
    details: dict = {}
    metrics: dict = {}
    prompt = ("In the current workspace, create a file named web_ok.txt whose exact content is WEB-OK, then reply "
              "with only WEB-OK.")
    try:
        info = _wait_json_line(proc, timeout=20)
        checks["startup_json_url"] = bool(info.get("url"))
        if not info.get("url"):
            details["early_stderr"] = proc.stderr.read()[:500] if proc.poll() is not None else ""
            raise RuntimeError("web server did not print url")
        url = info["url"]
        parsed = urllib.parse.urlsplit(url)
        base = f"http://127.0.0.1:{parsed.port}"
        query = urllib.parse.parse_qs(parsed.query)
        token = (query.get("token") or [""])[0]
        checks["token_present"] = bool(token)
        auth = {"Authorization": f"Bearer {token}"}
        origin = {"Origin": base}

        if product == "jeeves":
            page = _http(url, timeout=10)
            checks["index_200"] = page["status"] == 200 and "<html" in page["body"].lower()
            ping = _http(base + "/api/ping", headers=auth, timeout=10)
            checks["api_ping_ok"] = ping["status"] == 200 and '"build"' in ping["body"]
            created = _http(base + "/api/sessions", method="POST", headers={**auth, **origin},
                            body={"cwd": str(ws)}, timeout=15)
            checks["session_create_201"] = created["status"] in (200, 201)
            sid = None
            try:
                cdata = json.loads(created["body"])
                sid = (cdata.get("meta") or {}).get("id") or cdata.get("id") or (cdata.get("session") or {}).get("id")
            except Exception:
                pass
            checks["session_id_present"] = bool(sid)
            if sid:
                session_url = f"{base}/api/sessions/{sid}"
                turn_started = time.monotonic()
                sent = _http(session_url + "/message", method="POST", headers={**auth, **origin},
                             body={"text": prompt})
                checks["message_post_ok"] = sent["status"] == 200 and json.loads(sent["body"]).get("result") == "started"
                end = _jeeves_turn_end(session_url, auth) if checks["message_post_ok"] else None
                wall_turn = time.monotonic() - turn_started
                if end is not None:
                    details["turn_status"] = end.get("status")
                    checks["turn_completed"] = end.get("status") == "replied"
                    saved = _http(session_url, headers=auth)
                    transcript = json.loads(saved["body"]).get("transcript", []) if saved["status"] == 200 else []
                    answer = next((item["text"] for item in reversed(transcript) if item.get("kind") == "assistant"), "")
                    checks["history_has_answer"] = answer.strip() == "WEB-OK"
                checks["file_created"] = read_text(ws / "web_ok.txt").strip() == "WEB-OK"
                details["wall_turn_s"] = round(wall_turn, 2)
                metrics["wall_turn_s"] = round(wall_turn, 2)
        else:
            page = _http(url, timeout=10)
            checks["index_200"] = page["status"] == 200 and "freehand" in page["body"].lower()
            trust = _http(base + "/api/trust", method="POST", headers={**auth, **origin},
                          body={"cwd": str(ws), "trusted": True}, timeout=15)
            try:
                trust_ok = json.loads(trust["body"]).get("ok") is True
            except Exception:
                trust_ok = False
            checks["trust_granted"] = trust["status"] == 200 and trust_ok
            created = _http(base + "/api/sessions", method="POST", headers={**auth, **origin},
                            body={"cwd": str(ws)}, timeout=15)
            checks["session_create_ok"] = created["status"] in (200, 201)
            details["create_status"] = created["status"]
            details["create_body"] = created["body"][:300]
            sid = None
            try:
                sid = json.loads(created["body"]).get("id")
            except Exception:
                pass
            checks["session_id_present"] = bool(sid)
            details["session_id"] = sid
            if sid:
                t0 = time.monotonic()
                sent = _http(f"{base}/api/sessions/{sid}/message", method="POST", headers={**auth, **origin},
                             body={"text": prompt}, timeout=30)
                checks["message_post_ok"] = sent["status"] == 200 and '"started"' in sent["body"]
                details["send_body"] = sent["body"][:200]
                history_text = ""
                state = {}
                deadline = time.monotonic() + 200
                while time.monotonic() < deadline:
                    got = _http(f"{base}/api/sessions/{sid}", headers=auth, timeout=15)
                    if got["status"] == 200:
                        try:
                            gd = json.loads(got["body"])
                            state = gd.get("state") or {}
                            history_text = json.dumps(gd.get("history") or [], ensure_ascii=False)
                            if state.get("busy") is False and (read_text(ws / "web_ok.txt").strip() == "WEB-OK" or "WEB-OK" in history_text):
                                break
                        except Exception:
                            pass
                    time.sleep(1.0)
                wall_turn = time.monotonic() - t0
                details["wall_turn_s"] = round(wall_turn, 2)
                metrics["wall_turn_s"] = round(wall_turn, 2)
                details["model_calls"] = state.get("model_calls")
                checks["turn_completed"] = state.get("busy") is False and (state.get("model_calls") or 0) > 0
                checks["file_created"] = read_text(ws / "web_ok.txt").strip() == "WEB-OK"
                checks["history_has_answer"] = "WEB-OK" in history_text
                details["history_len"] = len(history_text)
    except Exception as exc:  # noqa: BLE001
        checks["exception"] = False
        details["error"] = f"{type(exc).__name__}: {exc}"
    finally:
        _terminate(proc)
    wall = time.monotonic() - t0
    record(product, "web_entry", bool(checks) and all(checks.values()), checks, metrics, wall,
           notes=json.dumps(details, ensure_ascii=False)[:500])


# --------------------------------------------------------------------------- pi RPC (pi-only entry)
def task_rpc(product: str, home: Path) -> None:
    if product != "pi":
        record(product, "rpc_entry", True, {"n/a": True}, {}, 0.0, notes="only pi documents an RPC stdio mode (N/A)")
        return
    ws = fresh_ws(product, "rpc_entry")
    env = base_env(product, home, ws)
    cmd = [PI_BIN, "--mode", "rpc", "--provider", "deepseek" if DEEPSEEK else "openai",
           "--model", MODEL, "--approve"]
    if DEEPSEEK:
        cmd += ["--thinking", "medium"]
    t0 = time.monotonic()
    proc = subprocess.Popen(cmd, cwd=str(ws), env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                            stderr=subprocess.PIPE, text=True, bufsize=1)
    q: queue.Queue = queue.Queue()
    errs: list[str] = []

    def rd_out():
        for line in proc.stdout:
            q.put(line.rstrip("\n"))

    def rd_err():
        for line in proc.stderr:
            errs.append(line.rstrip("\n"))

    threading.Thread(target=rd_out, daemon=True).start()
    threading.Thread(target=rd_err, daemon=True).start()
    checks: dict[str, bool] = {}
    details: dict = {}
    records: list[dict] = []
    try:
        proc.stdin.write(json.dumps({"id": "s1", "type": "get_state"}) + "\n")
        proc.stdin.flush()
        state_resp = None
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline:
            try:
                line = q.get(timeout=0.5)
            except queue.Empty:
                if proc.poll() is not None:
                    break
                continue
            if not line.strip():
                continue
            try:
                rec = json.loads(line)
            except Exception:
                continue
            records.append(rec)
            if rec.get("type") == "response" and rec.get("id") == "s1":
                state_resp = rec
                break
        checks["get_state_ok"] = bool(state_resp and state_resp.get("success") is True)
        prompt = ("In the current workspace, create a file named rpc_ok.txt whose exact content is RPC-OK, then "
                  "reply with only RPC-OK.")
        proc.stdin.write(json.dumps({"id": "p1", "type": "prompt", "message": prompt}) + "\n")
        proc.stdin.flush()
        prompt_resp = None
        settled = False
        texts = []
        deadline = time.monotonic() + 200
        while time.monotonic() < deadline and not settled:
            try:
                line = q.get(timeout=0.5)
            except queue.Empty:
                if proc.poll() is not None:
                    break
                continue
            if not line.strip():
                continue
            try:
                rec = json.loads(line)
            except Exception:
                continue
            records.append(rec)
            if rec.get("type") == "response" and rec.get("id") == "p1":
                prompt_resp = rec
            if rec.get("type") == "message_update":
                ev = rec.get("assistantMessageEvent") or {}
                if ev.get("type") == "text_delta":
                    texts.append(str(ev.get("delta", "")))
            if rec.get("type") == "agent_settled":
                settled = True
        checks["prompt_accepted"] = bool(prompt_resp and prompt_resp.get("success") is True)
        checks["settled"] = settled
        checks["file_created"] = read_text(ws / "rpc_ok.txt").strip() == "RPC-OK"
        checks["answer_contains"] = "RPC-OK" in "".join(texts)
        details["prompt_resp"] = prompt_resp
        details["answer"] = "".join(texts)[:120]
        details["agent_events"] = [r.get("type") for r in records if r.get("type") not in ("message_update", "message_start", "message_end", "turn_start", "turn_end")][:20]
    except Exception as exc:  # noqa: BLE001
        checks["exception"] = False
        details["error"] = f"{type(exc).__name__}: {exc}"
    finally:
        try:
            proc.stdin.close()
        except Exception:
            pass
        _terminate(proc)
    (raw_dir(product, "rpc_entry") / "rpc_records.json").write_text(json.dumps(records, ensure_ascii=False, indent=1), encoding="utf-8")
    record(product, "rpc_entry", all(checks.values()), checks, {}, time.monotonic() - t0,
           notes=f"{json.dumps(details, ensure_ascii=False)[:350]} stderr={''.join(errs)[-120:]!r}")


# --------------------------------------------------------------------------- interactive TUI (PTY)
def task_tui(product: str, home: Path) -> None:
    import fcntl
    import pty
    import select
    import struct
    import termios
    ws = fresh_ws(product, "tui_entry")
    tui_home = HOMES / f"{product}-tui"
    fresh_dir(tui_home)
    prepare_home(product, tui_home)
    env = base_env(product, tui_home, ws)
    env["TERM"] = "xterm-256color"
    prompt = ("In the current workspace, create a file named tui_ok.txt whose exact content is TUI-OK, then reply "
              "with only TUI-OK.")
    target = ws / "tui_ok.txt"
    if product == "jeeves":
        cmd = [JEEVES_BIN, "--provider", "deepseek" if DEEPSEEK else "openai-responses",
               "--model", MODEL, *(["--effort", "medium"] if DEEPSEEK else []), prompt]
    elif product == "freehand":
        cmd = [PYTHON, "-m", "freehand", *freehand_flags(), prompt]
    else:
        cmd = [PI_BIN, "--provider", "deepseek" if DEEPSEEK else "openai", "--model", MODEL,
               "--approve", *(["--thinking", "medium"] if DEEPSEEK else []), prompt]
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 40, 120, 0, 0))
    t0 = time.monotonic()
    proc = subprocess.Popen(cmd, cwd=str(ws), env=env, stdin=slave, stdout=slave, stderr=slave,
                            close_fds=True, start_new_session=True)
    os.close(slave)
    buf = b""
    entered = False
    elapsed_to_ok = None
    try:
        while time.monotonic() - t0 < 90:
            r, _, _ = select.select([master], [], [], 0.25)
            if r:
                try:
                    data = os.read(master, 65536)
                except OSError:
                    data = b""
                buf += data
                if len(buf) > 300_000:
                    buf = buf[-300_000:]
            elapsed = time.monotonic() - t0
            if elapsed > 2.0 and not entered:
                entered = True
                try:
                    os.write(master, b"\r")
                except OSError:
                    pass
            if target.is_file() and target.read_text(encoding="utf-8", errors="replace").strip() == "TUI-OK":
                elapsed_to_ok = time.monotonic() - t0
                break
            if proc.poll() is not None:
                break
    finally:
        try:
            os.write(master, b"\x03")
        except OSError:
            pass
        try:
            proc.wait(timeout=1.5)
        except Exception:
            _terminate(proc)
        try:
            os.close(master)
        except Exception:
            pass
    raw_text = buf.decode("utf-8", errors="replace")
    clean = re.sub(r"\x1b\][^\x07]*\x07", "", raw_text)
    clean = re.sub(r"\x1b\[[0-9;?]*[A-Za-z]", "", clean)
    clean = re.sub(r"\x1b[()][A-Za-z0-9]", "", clean)
    logd = raw_dir(product, "tui_entry")
    (logd / "pty_output.txt").write_text(raw_text, encoding="utf-8", errors="replace")
    file_ok = target.is_file() and target.read_text(encoding="utf-8", errors="replace").strip() == "TUI-OK"
    checks = {
        "file_created": file_ok,
        "answer_contains": "TUI-OK" in clean,
        "tui_rendered": len(raw_text) > 500,
    }
    metrics = {"time_to_file_s": round(elapsed_to_ok, 2) if elapsed_to_ok is not None else None}
    record(product, "tui_entry", all(checks.values()), checks, metrics,
           elapsed_to_ok if elapsed_to_ok is not None else (time.monotonic() - t0),
           notes=f"clean_tail={clean[-140:]!r}")


# --------------------------------------------------------------------------- local commands audit
def task_local_cli(product: str, home: Path) -> None:
    ws = SUITES / product / "ws" / "continue_session"
    env = base_env(product, home, ws)
    logd = raw_dir(product, "local_cli")
    checks: dict[str, bool] = {}
    details: dict = {}
    wall = 0.0
    if product == "jeeves":
        cmds = {
            "status": [JEEVES_BIN, "status"],
            "sessions_list": [JEEVES_BIN, "sessions", "list"],
            "stats": [JEEVES_BIN, "stats"],
            "skills": [JEEVES_BIN, "skills"],
            "doctor": [JEEVES_BIN, "doctor"],
        }
    elif product == "freehand":
        cmds = {
            "status": [PYTHON, "-m", "freehand", "status"],
            "sessions_list": [PYTHON, "-m", "freehand", "sessions"],
            "stats": [PYTHON, "-m", "freehand", "stats"],
            "skills": [PYTHON, "-m", "freehand", "skills"],
            "doctor": [PYTHON, "-m", "freehand", "doctor"],
        }
    else:
        cmds = {
            "auth_check": [PI_BIN, "auth", "check", "--provider", "deepseek" if DEEPSEEK else "openai", "--json"],
            "mcp_list": [PI_BIN, "mcp", "list", "--json"],
            "list_models": [PI_BIN, "--list-models", "deepseek" if DEEPSEEK else "gpt-6.2"],
        }
    for name, cmd in cmds.items():
        r = run_process(cmd, ws, env, timeout=40, log_dir=logd, label=name)
        wall += r["wall_s"]
        ok = r["exit"] == 0
        checks[name] = ok
        details[name] = {"exit": r["exit"], "out": (r["stdout"].strip().splitlines() or [""])[0][:120], "err": r["stderr"].strip()[:120]}
    record(product, "local_cli", all(checks.values()), checks, {}, wall,
           notes=json.dumps(details, ensure_ascii=False)[:450])


TASKS = {
    "version": lambda p, h: task_version(p, h),
    "qa_grounded": lambda p, h: task_qa(p, h),
    "fix_bug": lambda p, h: task_fix(p, h),
    "feature_script": lambda p, h: task_feature(p, h),
    "continue_session": lambda p, h: task_continue(p, h),
    "sessions_cli": lambda p, h: task_sessions(p, h),
    "mcp_entry": lambda p, h: task_mcp(p, h),
    "acp_entry": lambda p, h: task_acp(p, h),
    "web_entry": lambda p, h: task_web(p, h),
    "rpc_entry": lambda p, h: task_rpc(p, h),
    "tui_entry": lambda p, h: task_tui(p, h),
    "local_cli": lambda p, h: task_local_cli(p, h),
}
TASK_ORDER = ["version", "qa_grounded", "fix_bug", "feature_script", "continue_session", "sessions_cli",
              "mcp_entry", "acp_entry", "web_entry", "rpc_entry", "tui_entry", "local_cli"]
# dependencies: sessions_cli needs continue_session; local_cli/mcp need earlier data for sessions
NEEDS = {"sessions_cli": ["continue_session"], "local_cli": ["continue_session"]}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--products", default="jeeves,freehand,pi")
    ap.add_argument("--tasks", default=",".join(TASK_ORDER))
    ap.add_argument("--keep-results", action="store_true")
    args = ap.parse_args()
    products = [p.strip() for p in args.products.split(",") if p.strip()]
    tasks = [t.strip() for t in args.tasks.split(",") if t.strip()]
    if not api_key():
        sys.exit(f"set {KEY_ENV} or JEEVES_EVAL_KEY_FILE")
    if not args.keep_results:
        if RESULTS.exists():
            shutil.rmtree(RESULTS)
    RESULTS.mkdir(parents=True, exist_ok=True)
    for product in products:
        home = setup_home(product)
        for task in TASK_ORDER:
            if task not in tasks:
                continue
            TASKS[task](product, home)
    # merge with existing summary if partial run
    existing = []
    summary_path = RESULTS / "summary.json"
    if args.keep_results and summary_path.exists():
        try:
            existing = json.loads(summary_path.read_text(encoding="utf-8")).get("results", [])
        except Exception:
            existing = []
    merged = {}
    for row in existing + ALL_RESULTS:
        merged[(row["product"], row["task"])] = row
    all_rows = [merged[(p, t)] for p in PRODUCTS for t in TASK_ORDER if (p, t) in merged]
    summary = {
        "generated_at": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "model": MODEL,
        "requested_cli_effort": dict.fromkeys(PRODUCTS, "medium") if DEEPSEEK else {},
        "provider": ("deepseek (https://api.deepseek.com)" if DEEPSEEK
                     else "openai-responses (https://api.openai.com/v1)"),
        "entries": {
            "jeeves": {"binary": JEEVES_BIN},
            "freehand": {"entry": f"PYTHONPATH={FREEHAND_SRC} python3 -m freehand"},
            "pi": {"binary": PI_BIN},
        },
        "results": all_rows,
    }
    summary_path.write_text(json.dumps(summary, ensure_ascii=False, indent=2), encoding="utf-8")
    print(f"\nWrote {summary_path} ({len(all_rows)} rows)")


if __name__ == "__main__":
    main()
