"""One adapter per agent. Each runs one task in a prepared work directory and returns a RunResult.

Every adapter isolates the agent from the user's own setup: a throwaway config/home directory
under `scratch`, no session reuse, extensions and MCP off where the agent allows it. All three
talk to the same OpenAI-compatible endpoint described by `Model`.
"""

from __future__ import annotations

import json
import os
import secrets
import signal
import socket
import subprocess
import time
from dataclasses import dataclass, field
from pathlib import Path


@dataclass
class Model:
    base_url: str
    model: str
    key_env: str
    context_window: int = 128000


@dataclass
class RunResult:
    exit: str = "ok"
    seconds: float = 0.0
    input_tokens: int = 0
    output_tokens: int = 0
    tool_calls: int = 0
    reply: str = ""
    error: str = ""
    extra: dict = field(default_factory=dict)


def _env(scratch: Path, extra: dict[str, str]) -> dict[str, str]:
    env = {k: v for k, v in os.environ.items() if not k.startswith(("JEEVES_", "OPENCODE_", "PI_"))}
    env.update(
        {
            "XDG_CONFIG_HOME": str(scratch / "xdg-config"),
            "XDG_DATA_HOME": str(scratch / "xdg-data"),
            "XDG_STATE_HOME": str(scratch / "xdg-state"),
            "XDG_CACHE_HOME": str(scratch / "xdg-cache"),
        }
    )
    env.update(extra)
    return env


def _run(argv: list[str], cwd: Path, env: dict[str, str], timeout: float, log: Path) -> tuple[str, str, float]:
    env = dict(env, PWD=str(cwd))
    start = time.monotonic()
    with open(log, "wb") as err:
        proc = subprocess.Popen(
            argv, cwd=cwd, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=err, start_new_session=True
        )
        try:
            out, _ = proc.communicate(timeout=timeout)
            status = "ok" if proc.returncode == 0 else f"exit {proc.returncode}"
        except subprocess.TimeoutExpired:
            os.killpg(proc.pid, signal.SIGKILL)
            out, _ = proc.communicate()
            status = "timeout"
    return status, out.decode("utf-8", "replace"), time.monotonic() - start


def _jsonl(text: str):
    for line in text.split("\n"):
        line = line.strip()
        if line.startswith("{"):
            try:
                yield json.loads(line)
            except json.JSONDecodeError:
                continue


class _Socket:
    """NDJSON JSON-RPC over the Runtime's `runtime.sock`."""

    def __init__(self, path: Path):
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.connect(str(path))
        self.buffer = b""
        self.next_id = 0

    def send(self, method: str, params: dict) -> int:
        self.next_id += 1
        frame = {"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params}
        self.sock.sendall(json.dumps(frame).encode() + b"\n")
        return self.next_id

    def read(self, deadline: float) -> dict | None:
        while b"\n" not in self.buffer:
            left = deadline - time.monotonic()
            if left <= 0:
                raise TimeoutError
            self.sock.settimeout(left)
            chunk = self.sock.recv(65536)
            if not chunk:
                return None
            self.buffer += chunk
        line, self.buffer = self.buffer.split(b"\n", 1)
        return json.loads(line) if line.strip() else {}

    def call(self, method: str, params: dict, deadline: float) -> dict:
        wanted = self.send(method, params)
        while True:
            frame = self.read(deadline)
            if frame is None:
                raise ConnectionError("runtime closed the socket")
            if frame.get("id") == wanted:
                if "error" in frame:
                    raise RuntimeError(json.dumps(frame["error"]))
                return frame.get("result") or {}


def run_jeeves(task: str, work: Path, scratch: Path, model: Model, timeout: float, binary: str = "jeeves") -> RunResult:
    home = scratch / "jeeves-home"
    home.mkdir(parents=True, exist_ok=True)
    (home / "models-catalog.json").write_text(
        json.dumps(
            [
                {
                    "id": "bench",
                    "wire": "openai",
                    "key_env": model.key_env,
                    "base_url": model.base_url,
                    "model": model.model,
                    "small_model": model.model,
                    "context_window": model.context_window,
                }
            ]
        )
    )
    (home / "models.json").write_text(
        json.dumps(
            {
                "active": "bench",
                "profiles": [
                    {"id": "bench", "provider": "bench", "model": model.model, "small_model": model.model, "key_source": "env:" + model.key_env}
                ],
            }
        )
    )
    env = _env(
        scratch,
        {
            "PWD": str(work),
            "JEEVES_HOME": str(home),
            "JEEVES_PROVIDER": "bench",
            "JEEVES_OPS_TOKEN": secrets.token_hex(16),
            "JEEVES_PORT": "0",
            "JEEVES_WRITE": "1",
            "JEEVES_EXEC": "1",
            "JEEVES_APPROVAL": "on-request",
            "JEEVES_EXEC_TIMEOUT": "300",
        },
    )
    result = RunResult()
    start = time.monotonic()
    deadline = start + timeout
    with open(scratch / "jeeves.stderr.log", "wb") as log:
        proc = subprocess.Popen(
            [binary, "runtime"], cwd=work, env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=log, start_new_session=True
        )
        try:
            conn = _connect(home / "runtime.sock", proc, min(deadline, time.monotonic() + 60))
            _jeeves_turn(conn, task, work, deadline, result)
        except TimeoutError:
            result.exit = "timeout"
        except Exception as error:
            result.exit = "error"
            result.error = str(error)[:500]
        finally:
            result.seconds = time.monotonic() - start
            _stop(proc)
    return result


def _connect(path: Path, proc: subprocess.Popen, deadline: float) -> _Socket:
    while time.monotonic() < deadline:
        if proc.poll() is not None:
            raise RuntimeError(f"jeeves runtime exited with {proc.returncode} before opening its socket")
        try:
            return _Socket(path)
        except (FileNotFoundError, ConnectionRefusedError):
            time.sleep(0.2)
    raise RuntimeError("jeeves runtime did not open runtime.sock within 60s")


def _jeeves_turn(conn: _Socket, task: str, work: Path, deadline: float, result: RunResult) -> None:
    conn.call(
        "session/capabilities",
        {"platform": "cli", "transport": "unix-socket", "clientVersion": "cross-agent-bench", "features": ["approval"]},
        deadline,
    )
    conn.call("session/main", {}, deadline)
    request = "bench-" + secrets.token_hex(6)
    own_turn = f"interaction-turn-{request}"
    wanted = conn.send(
        "turn/start",
        {"sessionId": "jeeves-main", "message": task, "cwd": str(work), "stream": False, "requestId": request},
    )
    while True:
        frame = conn.read(deadline)
        if frame is None:
            raise ConnectionError("runtime closed the socket mid-turn")
        if frame.get("id") == wanted:
            if "error" in frame:
                result.exit = "error"
                result.error = json.dumps(frame["error"])[:500]
            return
        if frame.get("method") != "turn/notification":
            continue
        note = frame.get("params") or {}
        if note.get("turnId") not in (None, own_turn):
            continue
        kind = note.get("type")
        if kind == "toolStarted":
            result.tool_calls += 1
        elif kind == "approvalRequested":
            conn.send(
                "approval/respond",
                {
                    "turnId": note["turnId"],
                    "requestId": note["requestId"],
                    "approved": True,
                    "remember": "once",
                    "version": note.get("version", 1),
                },
            )
        elif kind == "turnCompleted":
            usage = note.get("usage") or {}
            result.input_tokens += int(usage.get("inputTokens", 0))
            result.output_tokens += int(usage.get("outputTokens", 0))
            result.reply = note.get("reply", "")
        elif kind == "error" and note.get("turnId") == own_turn:
            result.error = str(note.get("message", note))[:500]


def _stop(proc: subprocess.Popen) -> None:
    if proc.poll() is not None:
        return
    os.killpg(proc.pid, signal.SIGTERM)
    try:
        proc.wait(timeout=30)
    except subprocess.TimeoutExpired:
        os.killpg(proc.pid, signal.SIGKILL)
        proc.wait()


def run_opencode(task: str, work: Path, scratch: Path, model: Model, timeout: float) -> RunResult:
    config = {
        "$schema": "https://opencode.ai/config.json",
        "autoupdate": False,
        "share": "disabled",
        "provider": {
            "bench": {
                "npm": "@ai-sdk/openai-compatible",
                "name": "bench",
                "options": {"baseURL": model.base_url, "apiKey": "{env:%s}" % model.key_env},
                "models": {model.model: {"name": model.model, "limit": {"context": model.context_window, "output": 16384}}},
            }
        },
        "model": f"bench/{model.model}",
    }
    env = _env(
        scratch,
        {
            "OPENCODE_CONFIG_CONTENT": json.dumps(config),
            "OPENCODE_DISABLE_AUTOUPDATE": "1",
            "OPENCODE_DISABLE_PROJECT_CONFIG": "1",
            "OPENCODE_DISABLE_CLAUDE_CODE": "1",
            "OPENCODE_DISABLE_MODELS_FETCH": "1",
        },
    )
    argv = ["opencode", "run", "--standalone", "--format", "json", "--auto", "-m", f"bench/{model.model}", task]
    status, out, seconds = _run(argv, work, env, timeout, scratch / "opencode.stderr.log")
    (scratch / "opencode.stdout.jsonl").write_text(out)
    result = RunResult(exit=status, seconds=seconds)
    for event in _jsonl(out):
        part = event.get("part") or {}
        kind = event.get("type")
        if kind == "tool_use":
            result.tool_calls += 1
        elif kind == "text":
            result.reply = part.get("text", result.reply)
        elif kind == "step_finish":
            tokens = part.get("tokens") or {}
            cache = tokens.get("cache") or {}
            result.input_tokens += int(tokens.get("input", 0)) + int(cache.get("read", 0)) + int(cache.get("write", 0))
            result.output_tokens += int(tokens.get("output", 0)) + int(tokens.get("reasoning", 0))
        elif kind == "error":
            result.error = json.dumps(event.get("error", event))[:500]
    if result.error and result.exit == "ok":
        result.exit = "error"
    return result


def run_pi(task: str, work: Path, scratch: Path, model: Model, timeout: float) -> RunResult:
    agent_dir = scratch / "pi-agent"
    agent_dir.mkdir(parents=True, exist_ok=True)
    (agent_dir / "models.json").write_text(
        json.dumps(
            {
                "providers": {
                    "bench": {
                        "baseUrl": model.base_url,
                        "api": "openai-completions",
                        "apiKey": "$" + model.key_env,
                        "models": [{"id": model.model, "contextWindow": model.context_window, "maxTokens": 16384}],
                    }
                }
            }
        )
    )
    env = _env(scratch, {"PI_CODING_AGENT_DIR": str(agent_dir), "PI_OFFLINE": "1"})
    argv = [
        "pi", "-p", "--mode", "json", "--no-session",
        "--model", f"bench/{model.model}",
        "--no-extensions", "--no-skills", "--no-mcp", "--no-prompt-templates", "--no-context-files",
        task,
    ]
    status, out, seconds = _run(argv, work, env, timeout, scratch / "pi.stderr.log")
    (scratch / "pi.stdout.jsonl").write_text(out)
    result = RunResult(exit=status, seconds=seconds)
    for event in _jsonl(out):
        kind = event.get("type")
        if kind == "tool_execution_start":
            result.tool_calls += 1
        elif kind == "message_end":
            message = event.get("message") or {}
            if message.get("role") != "assistant":
                continue
            usage = message.get("usage") or {}
            result.input_tokens += int(usage.get("input", 0)) + int(usage.get("cacheRead", 0)) + int(usage.get("cacheWrite", 0))
            result.output_tokens += int(usage.get("output", 0))
            text = "".join(c.get("text", "") for c in message.get("content") or [] if isinstance(c, dict) and c.get("type") == "text")
            if text:
                result.reply = text
            if message.get("stopReason") == "error":
                result.error = str(message.get("errorMessage", "model error"))[:500]
    if result.error and result.exit == "ok":
        result.exit = "error"
    return result
