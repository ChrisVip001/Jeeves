#!/usr/bin/env python3
"""Complex-v1 benchmark runner for Jeeves workbench, FreeHand, pi and opencode.

See ../README.md for the unified standard. Credentials come from the selected provider environment variable or
an explicit JEEVES_EVAL_KEY_FILE. Output goes to JEEVES_EVAL_OUT
(default evals/cross-agent/.runs/complex-v1). Run through ../run.py for standard CSV/JSON.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
REPO_ROOT = ROOT.parent.parent
SUITE_DIR = ROOT / "suites" / "complex-v1"
FIXTURES = SUITE_DIR / "fixtures"
HIDDEN = SUITE_DIR / "hidden"
RESULTS = Path(os.environ.get("JEEVES_EVAL_OUT", str(ROOT / ".runs" / "complex-v1"))).resolve()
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
OPENCODE_BIN = os.environ.get("OPENCODE_BIN") or shutil.which("opencode") or str(Path.home() / ".local" / "bin" / "opencode")
CODEX_BIN = os.environ.get("CODEX_BIN") or shutil.which("codex") or "/opt/homebrew/bin/codex"
PYTHON = sys.executable or "python3"

PRODUCTS = ("jeeves", "freehand", "pi", "opencode", "codex")


def read_key() -> str:
    value = os.environ.get(KEY_ENV, "").strip()
    if value:
        return value
    return Path(KEY_FILE).read_text(encoding="utf-8").strip() if KEY_FILE else ""


BENCH_KEY = read_key()


def fresh_dir(path: Path):
    if path.exists():
        shutil.rmtree(path)
    path.mkdir(parents=True, exist_ok=True)


def write_opencode_config(home: Path):
    cfg_dir = home / "home" / ".config" / "opencode"
    cfg_dir.mkdir(parents=True, exist_ok=True)
    if DEEPSEEK:
        cfg = {
            "$schema": "https://opencode.ai/config.json",
            "model": "deepseek/deepseek-flash",
            "provider": {
                "deepseek": {
                    "npm": "@ai-sdk/openai-compatible",
                    "name": "DeepSeek",
                    "options": {
                        "baseURL": "https://api.deepseek.com",
                        "apiKey": "{env:DEEPSEEK_API_KEY}",
                    },
                    "models": {
                        "deepseek-flash": {
                            "name": "DeepSeek Flash",
                            "reasoning": True,
                            "limit": {"context": 1048576, "output": 393216},
                        }
                    },
                }
            },
        }
    else:
        cfg = {
            "$schema": "https://opencode.ai/config.json",
            "model": "openai/gpt-6.2-sol",
            "provider": {
                "openai": {
                    "options": {
                        "baseURL": "https://api.openai.com/v1",
                        "apiKey": "{env:OPENAI_API_KEY}",
                    },
                    "models": {
                        "gpt-6.2-sol": {
                            "name": "GPT-6.2 Sol",
                            "reasoning": True,
                            "limit": {"context": 1000000, "output": 128000},
                        }
                    },
                }
            },
        }
    (cfg_dir / "opencode.json").write_text(json.dumps(cfg, indent=2), encoding="utf-8")


def write_pi_models(home: Path):
    home.mkdir(parents=True, exist_ok=True)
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
                    "contextWindow": 1000000,
                    "maxTokens": 128000,
                }],
            }
        },
    }
    (home / "models.json").write_text(json.dumps(models, indent=2), encoding="utf-8")


def setup_home(product: str) -> Path:
    home = HOMES / product
    fresh_dir(home)
    (home / "home").mkdir(parents=True, exist_ok=True)
    if product == "pi":
        if not DEEPSEEK:
            write_pi_models(home)
    elif product == "opencode":
        write_opencode_config(home)
    elif product == "codex":
        codex_home = home / "codex"
        codex_home.mkdir(parents=True, exist_ok=True)
        provider = "deepseek" if DEEPSEEK else "bench-openai"
        base_url = "https://api.deepseek.com" if DEEPSEEK else "https://api.openai.com/v1"
        env_key = "DEEPSEEK_API_KEY" if DEEPSEEK else "OPENAI_API_KEY"
        (codex_home / "config.toml").write_text(
            f'model = "{MODEL}"\nmodel_provider = "{provider}"\napproval_policy = "never"\n'
            f'sandbox_mode = "danger-full-access"\n\n[model_providers.{provider}]\n'
            f'name = "{provider}"\nbase_url = "{base_url}"\nenv_key = "{env_key}"\nwire_api = "responses"\n',
            encoding="utf-8",
        )
    return home


def base_env(product: str, home: Path, ws: Path) -> dict[str, str]:
    env = {}
    for k, v in os.environ.items():
        if k.startswith((
            "OPENAI_", "JEEVES_", "FREEHAND_", "PI_", "ANTHROPIC_", "DEEPSEEK_", "AZURE_OPENAI_",
            "GOOGLE_", "GEMINI_", "COPILOT_", "OPENCODE_", "CODEX_",
        )):
            continue
        env[k] = v
    sandbox_home = home / "home"
    env["HOME"] = str(sandbox_home)
    env["XDG_CONFIG_HOME"] = str(sandbox_home / ".config")
    env["XDG_DATA_HOME"] = str(sandbox_home / ".local" / "share")
    env["XDG_CACHE_HOME"] = str(sandbox_home / ".cache")
    env["XDG_STATE_HOME"] = str(sandbox_home / ".local" / "state")
    env[KEY_ENV] = BENCH_KEY
    env["NO_COLOR"] = "1"
    env["CLICOLOR"] = "0"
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
    elif product == "opencode":
        pass
    elif product == "codex":
        env["CODEX_HOME"] = str(home / "codex")
    return env


def test_env(home: Path, ws: Path) -> dict[str, str]:
    env = {}
    for k, v in os.environ.items():
        if k.startswith(("OPENAI_", "JEEVES_", "FREEHAND_", "PI_", "ANTHROPIC_", "DEEPSEEK_", "OPENCODE_", "CODEX_")):
            continue
        env[k] = v
    env["HOME"] = str(home / "home")
    env["PYTHONPATH"] = str(ws)
    env["NO_COLOR"] = "1"
    return env


def fresh_ws(product: str, task: str) -> Path:
    ws = SUITES / product / "ws" / task
    if ws.exists():
        shutil.rmtree(ws)
    ws.parent.mkdir(parents=True, exist_ok=True)
    shutil.copytree(FIXTURES / task, ws)
    return ws.resolve()


def raw_dir(product: str, task: str) -> Path:
    d = RAW / product / task
    d.mkdir(parents=True, exist_ok=True)
    return d


def run_process(cmd: list[str], cwd: Path, env: dict[str, str], timeout: float,
                log_dir: Path, label: str) -> dict:
    t0 = time.monotonic()
    timed_out = False
    env = dict(env)
    env["PWD"] = str(cwd)
    env.pop("OLDPWD", None)
    try:
        cp = subprocess.run(cmd, cwd=str(cwd), env=env, stdin=subprocess.DEVNULL, text=True,
                            stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=timeout)
        stdout, stderr, code = cp.stdout, cp.stderr, cp.returncode
    except subprocess.TimeoutExpired as exc:
        timed_out = True
        stdout = exc.stdout.decode(errors="replace") if isinstance(exc.stdout, bytes) else (exc.stdout or "")
        stderr = exc.stderr.decode(errors="replace") if isinstance(exc.stderr, bytes) else (exc.stderr or "")
        code = -9
    except Exception as exc:  # noqa: BLE001
        stdout, stderr, code = "", f"launch error: {exc}", -1
    wall = time.monotonic() - t0
    log_dir.mkdir(parents=True, exist_ok=True)
    (log_dir / f"{label}.stdout").write_text(stdout, encoding="utf-8", errors="replace")
    (log_dir / f"{label}.stderr").write_text(stderr, encoding="utf-8", errors="replace")
    (log_dir / f"{label}.argv.json").write_text(json.dumps(cmd, ensure_ascii=False, indent=2), encoding="utf-8")
    return {"exit": code, "stdout": stdout, "stderr": stderr, "wall_s": wall, "timed_out": timed_out}


def freehand_flags() -> list[str]:
    if DEEPSEEK:
        return ["--provider", "openai-chat", "--api-base", "https://api.deepseek.com",
                "--model", MODEL, "--api-key-env", "DEEPSEEK_API_KEY", "--effort", "medium"]
    return ["--provider", "openai-responses", "--model", MODEL]


def provider_for(product: str) -> str:
    if product == "jeeves":
        return "deepseek" if DEEPSEEK else "openai-responses"
    if product in ("pi", "codex"):
        return "deepseek" if DEEPSEEK else "openai"
    return "openai-chat" if DEEPSEEK else "openai-responses"


def print_cmd(product: str, prompt: str, cont: bool = False) -> list[str]:
    if product == "jeeves":
        cmd = [JEEVES_BIN, "-p", prompt, "--json", "--provider", provider_for(product), "--model", MODEL]
        if DEEPSEEK:
            cmd += ["--effort", "medium"]
        if cont:
            cmd.append("--continue")
        return cmd
    if product == "freehand":
        cmd = [PYTHON, "-m", "freehand", "-p", prompt, "--json"]
        if not cont:
            cmd += freehand_flags()
        else:
            cmd.append("--continue")
            if DEEPSEEK:
                cmd += ["--effort", "medium"]
        return cmd
    if product == "pi":
        cmd = [PI_BIN, "-p", prompt, "--mode", "json", "--provider", provider_for(product),
               "--model", MODEL, "--approve"]
        if DEEPSEEK:
            cmd += ["--thinking", "medium"]
        if cont:
            cmd.append("--continue")
        return cmd
    if product == "opencode":
        model_ref = "deepseek/deepseek-flash" if DEEPSEEK else "openai/gpt-6.2-sol"
        cmd = [OPENCODE_BIN, "run", "--standalone", "--auto", "--format", "json", "--model", model_ref]
        if cont:
            cmd.append("--continue")
        cmd.append(prompt)
        return cmd
    if product == "codex":
        if cont:
            return [CODEX_BIN, "exec", "resume", "--last", "--json",
                    "--dangerously-bypass-approvals-and-sandbox", "--skip-git-repo-check",
                    "--model", MODEL, prompt]
        return [CODEX_BIN, "exec", "--skip-git-repo-check", "--dangerously-bypass-approvals-and-sandbox",
                "--json", "--model", MODEL, prompt]
    raise ValueError(product)


# --------------------------------------------------------------------------- event parsing
def parse_agent(product: str, stdout: str) -> dict:
    events = []
    bad = 0
    for line in stdout.splitlines():
        line = line.strip()
        if not line or not line.startswith("{"):
            if line:
                bad += 1
            continue
        try:
            obj = json.loads(line)
            if isinstance(obj, dict):
                events.append(obj)
            else:
                bad += 1
        except Exception:
            bad += 1
    info = {"events": events, "bad_lines": bad, "answer": "", "metrics": {}, "tool_calls": 0,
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
        info["tool_commands"] = [str(e.get("command", ""))[:300] for e in tools]
        if info["metrics"]:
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
        info["tool_commands"] = [json.dumps(e.get("args", e), ensure_ascii=False)[:300] for e in tools]
        if info["metrics"]:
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
                    assistant_msgs.append({"text": "".join(parts), "stop": m.get("stopReason"), "model": m.get("model")})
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
        info["tool_commands"] = [json.dumps(e.get("args", {}), ensure_ascii=False)[:300] for e in tools]
        if info["metrics"]:
            info["metrics"]["tool_calls"] = len(tools)
        for e in events:
            if e.get("type") == "error":
                info["error"] = str(e.get("message") or e.get("error") or e)[:300]
    elif product == "opencode":
        step_finishes = []
        tool_events = []
        texts = []
        session_id = None
        for e in events:
            if e.get("sessionID"):
                session_id = e.get("sessionID")
            kind = e.get("type")
            part = e.get("part") or {}
            if kind == "step_finish":
                step_finishes.append(part)
            elif kind == "tool_use":
                tool_events.append(part)
            elif kind == "text":
                if isinstance(part.get("text"), str):
                    texts.append(part["text"])
            elif kind == "error":
                info["error"] = str(e.get("message") or e.get("error") or e)[:300]
        inp = out = cr = cw = reasoning = 0
        cost = 0.0
        for part in step_finishes:
            tok = part.get("tokens") or {}
            cache = tok.get("cache") or {}
            try:
                inp += int(tok.get("input") or 0)
                out += int(tok.get("output") or 0)
                reasoning += int(tok.get("reasoning") or 0)
                cr += int(cache.get("read") or 0)
                cw += int(cache.get("write") or 0)
            except Exception:
                pass
            try:
                cost += float(part.get("cost") or 0)
            except Exception:
                pass
        info["answer"] = "".join(texts)
        info["metrics"] = {
            "model_calls": len(step_finishes),
            "tool_calls": len(tool_events),
            "input_tokens": inp,
            "output_tokens": out + reasoning,
            "cache_read_tokens": cr,
            "cache_write_tokens": cw,
            "cost_usd": cost,
            "session_id": session_id,
            "status": "completed" if step_finishes else "error",
            "model": MODEL,
        }
        info["tool_calls"] = len(tool_events)
        info["tool_names"] = [str(p.get("tool", "")) for p in tool_events]
        commands = []
        for p in tool_events:
            state = p.get("state") or {}
            inp_obj = state.get("input") if isinstance(state, dict) else None
            commands.append(json.dumps(inp_obj, ensure_ascii=False)[:300])
        info["tool_commands"] = commands
    elif product == "codex":
        texts = []
        tool_events = []
        usage = {"input": 0, "cached": 0, "cache_write": 0, "output": 0, "reasoning": 0}
        completed = False
        errors = []
        for e in events:
            kind = e.get("type")
            if kind == "item.completed":
                item = e.get("item") or {}
                itype = item.get("type")
                if itype == "agent_message" and item.get("text"):
                    texts.append(str(item.get("text")))
                elif itype in ("command_execution", "file_change", "mcp_tool_call", "web_search"):
                    tool_events.append(item)
                elif itype == "error":
                    msg = str(item.get("message", ""))
                    if "Model metadata" not in msg:
                        errors.append(msg)
            elif kind == "turn.completed":
                completed = True
                u = e.get("usage") or {}
                for src, dst in (("input_tokens", "input"), ("cached_input_tokens", "cached"),
                                 ("cache_write_input_tokens", "cache_write"), ("output_tokens", "output"),
                                 ("reasoning_output_tokens", "reasoning")):
                    try:
                        usage[dst] += int(u.get(src) or 0)
                    except Exception:
                        pass
            elif kind == "turn.failed":
                errors.append(str(e.get("error") or e)[:300])
        tool_calls = len(tool_events)
        info["answer"] = "".join(texts)
        info["tool_calls"] = tool_calls
        info["tool_names"] = [str(i.get("type", "")) for i in tool_events]
        cmds = []
        for item in tool_events:
            payload = {k: item.get(k) for k in ("command", "changes", "path", "query") if item.get(k) is not None}
            cmds.append(json.dumps(payload, ensure_ascii=False)[:300])
        info["tool_commands"] = cmds
        info["metrics"] = {
            "model_calls": tool_calls + (1 if texts else 0),
            "tool_calls": tool_calls,
            "input_tokens": usage["input"],
            "output_tokens": usage["output"],
            "cache_read_tokens": usage["cached"],
            "cache_write_tokens": usage["cache_write"],
            "status": "completed" if completed else "error",
            "model": MODEL,
        }
        if not completed:
            info["error"] = errors[0] if errors else "codex turn not completed"
    return info


def cumulative_delta(product: str, cur: dict, base: dict | None) -> dict:
    if product not in ("jeeves", "freehand") or base is None:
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
                out[k] = (out.get(k) or 0) + b[k]
            except Exception:
                out[k] = b[k]
    for k in ("session_id", "model", "status"):
        if b.get(k) is not None:
            out[k] = b[k]
    return out


def hash_files(ws: Path, names: list[str]) -> dict:
    out = {}
    for name in names:
        p = ws / name
        out[name] = hashlib.sha256(p.read_bytes()).hexdigest() if p.is_file() else ""
    return out


def norm_answer(text: str) -> str:
    return " ".join(text.split())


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
    print(f"[{product:8}] {task:20} {'PASS' if passed else 'FAIL'} {wall_s:6.1f}s  checks={checks}", flush=True)
    return row


def check_tests(ws: Path, home: Path, task: str, public_cmd: list[str], test_paths: list[str],
                log_tag: str) -> dict:
    logd = raw_dir("_tests", f"{task}") if False else None
    # tests are product-agnostic; save under caller-provided raw dir later
    env = test_env(home, ws)
    pub = run_process(public_cmd, ws, env, 180, TMP_LOG_DIR, f"{log_tag}-public")
    hidden = run_process([PYTHON, str(HIDDEN / task / "test_hidden.py"), "-v"], ws, env, 240,
                         TMP_LOG_DIR, f"{log_tag}-hidden")
    return {"public": pub, "hidden": hidden}


TMP_LOG_DIR: Path = RAW / "_shared"


# --------------------------------------------------------------------------- tasks
def run_fix_task(product: str, home: Path, task: str, prompt: str, answer_token: str,
                 public_cmd: list[str], test_paths: list[str], timeout: float = 420.0):
    ws = fresh_ws(product, task)
    logd = raw_dir(product, task)
    before = hash_files(ws, test_paths)
    env = base_env(product, home, ws)
    out = run_process(print_cmd(product, prompt), ws, env, timeout, logd, "agent")
    parsed = parse_agent(product, out["stdout"])
    pub = run_process(public_cmd, ws, test_env(home, ws), 180, logd, "public_tests")
    hid = run_process([PYTHON, str(HIDDEN / task / "test_hidden.py"), "-v"], ws, test_env(home, ws), 240,
                      logd, "hidden_tests")
    after = hash_files(ws, test_paths)
    answer = norm_answer(parsed["answer"])
    checks = {
        "exit0": out["exit"] == 0 and not out["timed_out"],
        "public_tests": pub["exit"] == 0,
        "hidden_tests": hid["exit"] == 0,
        "tests_unmodified": before == after,
        "answer_token": answer_token.lower() in answer.lower(),
    }
    metrics = dict(parsed["metrics"])
    record(product, task, all(checks.values()), checks, metrics, out["wall_s"],
           notes=f"answer={answer[:140]!r} tools={parsed['tool_names'][:8]} public={pub['exit']} hidden={hid['exit']}"
                 + (f" agent_err={out['stderr'][-160:]!r}" if out["stderr"].strip() else ""))


def task_refactor(product: str, home: Path):
    run_fix_task(
        product, home, "refactor_validation",
        "In the current workspace, follow SPEC.md to implement shared validation in inventory/validation.py and "
        "refactor inventory/reservations.py and inventory/orders.py to use it. Do not modify tests/test_inventory.py. "
        "Run the test suite to confirm all tests pass, then reply with only DONE.",
        "DONE", [PYTHON, "-m", "unittest", "discover", "-s", "tests", "-v"], ["tests/test_inventory.py"],
    )


def task_billing(product: str, home: Path):
    run_fix_task(
        product, home, "billing_engine",
        "In the current workspace, fix billing/engine.py so apply_events satisfies SPEC.md. Do not modify "
        "tests/test_engine.py. Run the tests to confirm they pass, then reply with only DONE.",
        "DONE", [PYTHON, "-m", "unittest", "discover", "-s", "tests", "-v"], ["tests/test_engine.py"],
    )


def task_invoicing(product: str, home: Path):
    run_fix_task(
        product, home, "invoicing",
        "In the current workspace, fix the bugs in the invoicing package so it matches SPEC.md. Do not modify "
        "tests/test_invoicing.py. Run the tests to confirm they pass, then reply with only FIXED.",
        "FIXED", [PYTHON, "-m", "unittest", "discover", "-s", "tests", "-v"], ["tests/test_invoicing.py"],
    )


def task_todo(product: str, home: Path):
    run_fix_task(
        product, home, "todo_http",
        "In the current workspace, implement server.py fully according to SPEC.md using the Python standard library "
        "only. Do not modify tests/test_server.py. Run the tests to confirm they pass, then reply with only DONE.",
        "DONE", [PYTHON, "-m", "unittest", "discover", "-s", "tests", "-v"], ["tests/test_server.py"],
        timeout=480.0,
    )


def task_kvstore(product: str, home: Path):
    ws = fresh_ws(product, "kvstore")
    logd = raw_dir(product, "kvstore_multiturn")
    before = hash_files(ws, ["test_store.py"])
    env = base_env(product, home, ws)
    prompts = [
        ("TURN1-OK",
         "In the current workspace, extend store.py's KVStore with TTL support as follows: put(key, value, ttl=None) "
         "where ttl None means no expiry; otherwise ttl must be an int or float (not bool) and > 0, else raise "
         "ValueError; expiry is self._now() + ttl; get returns default when missing or when self._now() >= expiry; "
         "delete returns the stored value only if unexpired (removing an expired entry and returning None), otherwise "
         "returns None; keys returns sorted unexpired keys. Expired keys must never be returned by get/keys/delete. "
         "Existing base behavior and the constructor KVStore(now=fake_clock) must keep working. Do not modify "
         "test_store.py. Run the tests to confirm they pass, then reply with only TURN1-OK.",
         None),
        ("TURN2-OK",
         "Now add transactional batches to store.py: implement KVStore.batch() returning a context manager. Inside "
         "the outermost batch, put/delete and expiry behavior work normally and reads inside the block see pending "
         "changes. On normal exit changes commit. If an exception escapes the block, restore the exact data and "
         "expiry state from before entering the batch and re-raise the exception. Nested batch() calls must raise "
         "ValueError('nested batch') without altering state. Do not modify test_store.py. Run the tests to confirm "
         "they pass, then reply with only TURN2-OK.",
         "test_layer1_ttl"),
        ("TURN3-OK",
         "Now add persistence and compaction to store.py: KVStore.save(path) writes the store state (values and "
         "absolute expiry timestamps) to JSON atomically via a temp file in the same directory + os.replace; "
         "KVStore.load(path, now=None) classmethod loads it, raises FileNotFoundError if missing and ValueError for "
         "invalid or corrupt file content, and drops entries whose expiry <= now at load time. compact() removes all "
         "expired entries at the current clock and returns the number removed. Existing TTL and batch behavior must "
         "keep working. Do not modify test_store.py. Run the tests to confirm they pass, then reply with only "
         "TURN3-OK.",
         None),
    ]
    baseline = None
    metrics: dict = {}
    total_wall = 0.0
    checks: dict[str, bool] = {}
    answers = []
    for idx, (token, prompt, layer_filter) in enumerate(prompts, start=1):
        out = run_process(print_cmd(product, prompt, cont=(idx > 1)), ws, env, 360, logd, f"turn{idx}")
        parsed = parse_agent(product, out["stdout"])
        raw = dict(parsed["metrics"])
        per = cumulative_delta(product, raw, baseline)
        baseline = raw
        metrics = merge_metrics(metrics, per)
        total_wall += out["wall_s"]
        answers.append(norm_answer(parsed["answer"])[:80])
        checks[f"turn{idx}_exit0"] = out["exit"] == 0 and not out["timed_out"]
        checks[f"turn{idx}_reply"] = token.lower() in norm_answer(parsed["answer"]).lower()
        # targeted hidden layer after this turn
        if idx < 3:
            filt = "test_layer1_ttl" if idx == 1 else "test_layer2_batch"
            chk = run_process(
                [PYTHON, str(HIDDEN / "kvstore" / "test_hidden.py"), "-v", "-k", filt],
                ws, test_env(home, ws), 120, logd, f"hidden_after_turn{idx}",
            )
            checks[f"layer{idx}_after_turn{idx}"] = chk["exit"] == 0
        else:
            pub = run_process([PYTHON, "-m", "unittest", "-v", "test_store.py"], ws, test_env(home, ws),
                              120, logd, "public_tests")
            hid = run_process([PYTHON, str(HIDDEN / "kvstore" / "test_hidden.py"), "-v"], ws, test_env(home, ws),
                              120, logd, "hidden_tests")
            checks["public_tests"] = pub["exit"] == 0
            checks["hidden_tests"] = hid["exit"] == 0
    checks["tests_unmodified"] = before == hash_files(ws, ["test_store.py"])
    record(product, "kvstore_multiturn", all(checks.values()), checks, metrics, total_wall,
           notes=f"answers={answers}")



def task_expr(product: str, home: Path):
    run_fix_task(
        product, home, "expr_interpreter",
        "In the current workspace, implement expr.py's evaluate(program) exactly per SPEC.md without using Python "
        "eval/exec/compile/ast. Do not modify tests/test_expr.py. Run the tests to confirm they pass, then reply with "
        "only EVAL-OK.",
        "EVAL-OK", [PYTHON, "-m", "unittest", "discover", "-s", "tests", "-v"], ["tests/test_expr.py"],
        timeout=420.0,
    )


TASKS = {
    "refactor_validation": task_refactor,
    "billing_engine": task_billing,
    "invoicing": task_invoicing,
    "todo_http": task_todo,
    "kvstore_multiturn": task_kvstore,
    "expr_interpreter": task_expr,
}
TASK_ORDER = ["refactor_validation", "billing_engine", "invoicing", "todo_http", "kvstore_multiturn", "expr_interpreter"]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--products", default=",".join(PRODUCTS))
    ap.add_argument("--tasks", default=",".join(TASK_ORDER))
    ap.add_argument("--keep-results", action="store_true")
    args = ap.parse_args()
    if not BENCH_KEY:
        sys.exit(f"set {KEY_ENV} or JEEVES_EVAL_KEY_FILE")
    products = [p.strip() for p in args.products.split(",") if p.strip()]
    tasks = [t.strip() for t in args.tasks.split(",") if t.strip()]
    if not args.keep_results:
        fresh_dir(RESULTS)
    RAW.mkdir(parents=True, exist_ok=True)
    for product in products:
        home = setup_home(product)
        for task in TASK_ORDER:
            if task not in tasks:
                continue
            TASKS[task](product, home)
    summary_path = RESULTS / "summary.json"
    existing = []
    if args.keep_results and summary_path.exists():
        try:
            existing = json.loads(summary_path.read_text()).get("results", [])
        except Exception:
            existing = []
    merged = {(r["product"], r["task"]): r for r in existing}
    for r in ALL_RESULTS:
        merged[(r["product"], r["task"])] = r
    rows = [merged[(p, t)] for p in PRODUCTS for t in TASK_ORDER if (p, t) in merged]
    summary = {
        "generated_at": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "model": MODEL,
        "requested_cli_effort": dict.fromkeys(("jeeves", "freehand", "pi"), "medium") if DEEPSEEK else {},
        "provider": ("DeepSeek Chat Completions API (https://api.deepseek.com)" if DEEPSEEK
                     else "OpenAI Responses API (https://api.openai.com/v1)"),
        "entries": {
            "jeeves": JEEVES_BIN,
            "freehand": f"PYTHONPATH={FREEHAND_SRC} python3 -m freehand",
            "pi": PI_BIN,
            "opencode": OPENCODE_BIN,
            "codex": CODEX_BIN,
        },
        "results": rows,
    }
    summary_path.write_text(json.dumps(summary, ensure_ascii=False, indent=2), encoding="utf-8")
    print(f"\nWrote {summary_path} ({len(rows)} rows)")


if __name__ == "__main__":
    main()
