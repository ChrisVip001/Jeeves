"""One adapter per agent. Each runs one task in a prepared work directory and returns a RunResult.

Every adapter isolates the agent from the user's own setup: a throwaway config/home directory
under `scratch`, no session reuse, extensions and MCP off where the agent allows it. All agents
talk to the same OpenAI-compatible endpoint described by `Model`.
"""

from __future__ import annotations

import json
import os
import secrets
import select
import signal
import socket
import subprocess
import time
from collections.abc import Callable
from contextlib import ExitStack, contextmanager
from dataclasses import dataclass, field
from pathlib import Path
from urllib.parse import urlsplit

from research_sandbox import ResearchSandbox


@dataclass
class Model:
    base_url: str
    model: str
    key_env: str
    context_window: int = 128000
    proxy_key: str = "bench-proxy"
    sandbox: ResearchSandbox | None = None
    upstream_url: str | None = None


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


def _env(scratch: Path, model: Model, extra: dict[str, str]) -> dict[str, str]:
    prefixes = ("JEEVES_", "OPENCODE_", "PI_", "HERMES_", "DSH_")
    if model.sandbox:
        env = {k: os.environ[k] for k in ("PATH", "LANG", "LC_ALL") if k in os.environ}
        env.update(HOME=str(model.sandbox.home), TMPDIR=str(model.sandbox.tmp))
    else:
        env = {k: v for k, v in os.environ.items() if not k.startswith(prefixes)}
    env.update(
        {
            "XDG_CONFIG_HOME": str(scratch / "xdg-config"),
            "XDG_DATA_HOME": str(scratch / "xdg-data"),
            "XDG_STATE_HOME": str(scratch / "xdg-state"),
            "XDG_CACHE_HOME": str(scratch / "xdg-cache"),
        }
    )
    env.update(extra)
    env[model.key_env] = model.proxy_key
    return env


def _argv(model: Model, argv: list[str], env: dict[str, str]) -> list[str]:
    return model.sandbox.wrap(argv, env) if model.sandbox else argv


def _run(model: Model, argv: list[str], cwd: Path, env: dict[str, str], timeout: float, log: Path) -> tuple[str, str, float]:
    env = dict(env, PWD=str(cwd))
    start = time.monotonic()
    with open(log, "wb") as err:
        proc = subprocess.Popen(
            _argv(model, argv, env), cwd=cwd, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=err, start_new_session=True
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


def run_jeeves(
    task: str, work: Path, scratch: Path, model: Model, timeout: float,
    binary: str = "jeeves", tool_policy: str | None = None,
    acceptance_socket: Path | None = None, foreground_timeout: int | None = None,
    soul: Path | None = None, setup_rpc: Callable[[_Socket, float], None] | None = None,
    public_dns: bool = False,
) -> RunResult:
    start = time.monotonic()
    deadline = start + timeout
    result = RunResult()
    with ExitStack() as session:
        try:
            conn = session.enter_context(jeeves_runtime(work, scratch, model, binary, deadline, tool_policy,
                                                        acceptance_socket, foreground_timeout, soul, public_dns))
            jeeves_turn(conn, task, work, deadline, result, scoped=model.sandbox is not None, setup_rpc=setup_rpc)
        except TimeoutError:
            result.exit = "timeout"
        except Exception as error:
            result.exit = "error"
            result.error = str(error)[:500]
        result.seconds = time.monotonic() - start
    return result


@contextmanager
def jeeves_runtime(
    work: Path, scratch: Path, model: Model, binary: str, deadline: float,
    tool_policy: str | None = None, acceptance_socket: Path | None = None,
    foreground_timeout: int | None = None, soul: Path | None = None, public_dns: bool = False,
):
    home = scratch / "jeeves-home"
    home.mkdir(parents=True, exist_ok=True)
    if soul is not None:
        (home / "SOUL.md").write_bytes(soul.read_bytes())
    (home / "models-catalog.json").write_text(
        json.dumps(
            [
                {
                    "id": "bench",
                    "wire": "deepseek" if urlsplit(model.upstream_url or model.base_url).hostname == "api.deepseek.com" else "openai",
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
    from sys import path as python_path
    python_path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
    from fixture_profile import write_profile
    runtime = dict(write_enabled=True, exec_enabled=True, approval="on-request", exec_timeout_secs=300)
    if tool_policy is not None:
        runtime["tool_policy"] = tool_policy
    if foreground_timeout is not None:
        runtime["exec_foreground_timeout_secs"] = foreground_timeout
    runtime["public_dns"] = public_dns
    write_profile(home, **runtime)
    env = _env(
        scratch,
        model,
        {
            "PWD": str(work),
            "JEEVES_HOME": str(home),
            "JEEVES_PROVIDER": "bench",
            "JEEVES_OPS_TOKEN": secrets.token_hex(16),
            "JEEVES_PORT": "0",
        },
    )
    if acceptance_socket is not None:
        env["JEEVES_ACCEPTANCE_SOCKET"] = str(acceptance_socket)
    with open(scratch / "jeeves.stderr.log", "wb") as log:
        proc = subprocess.Popen(
            _argv(model, [binary, "runtime"], env), cwd=work, env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=log, start_new_session=True
        )
        try:
            conn = _connect(home / "runtime.sock", proc, min(deadline, time.monotonic() + 60))
            with conn.sock:
                yield conn
        finally:
            _stop(proc)


def _connect(path: Path, proc: subprocess.Popen, deadline: float) -> _Socket:
    while time.monotonic() < deadline:
        if proc.poll() is not None:
            raise RuntimeError(f"jeeves runtime exited with {proc.returncode} before opening its socket")
        try:
            return _Socket(path)
        except (FileNotFoundError, ConnectionRefusedError):
            time.sleep(0.2)
    raise RuntimeError("jeeves runtime did not open runtime.sock within 60s")


def jeeves_turn(
    conn: _Socket, task: str, work: Path, deadline: float, result: RunResult,
    scoped: bool, setup_rpc: Callable[[_Socket, float], None] | None = None, approve_requests: bool = True,
) -> None:
    conn.call(
        "session/capabilities",
        {"platform": "cli", "transport": "unix-socket", "clientVersion": "cross-agent-bench", "features": ["approval"]},
        deadline,
    )
    conn.call("session/main", {}, deadline)
    if setup_rpc is not None:
        setup_rpc(conn, deadline)
    request = "bench-" + secrets.token_hex(6)
    own_turn = f"interaction-turn-{request}"
    params = {"sessionId": "jeeves-main", "message": task, "cwd": str(work), "stream": False, "requestId": request}
    if scoped:
        params["localSourceScope"] = {
            "sourcePaths": sorted(p.relative_to(work).as_posix() for p in (work / "sources").rglob("*") if p.is_file()),
            "outputPath": "findings.json",
            "verifyQuotes": True,
        }
    wanted = conn.send("turn/start", params)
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
            result.extra["approval_requests"] = result.extra.get("approval_requests", 0) + 1
            conn.send(
                "approval/respond",
                {
                    "turnId": note["turnId"],
                    "requestId": note["requestId"],
                    "approved": approve_requests,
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
        model,
        {
            "OPENCODE_CONFIG_CONTENT": json.dumps(config),
            "OPENCODE_DISABLE_AUTOUPDATE": "1",
            "OPENCODE_DISABLE_PROJECT_CONFIG": "1",
            "OPENCODE_DISABLE_CLAUDE_CODE": "1",
            "OPENCODE_DISABLE_MODELS_FETCH": "1",
        },
    )
    args = ["--format", "json", "--auto", "-m", f"bench/{model.model}", task]
    if model.sandbox:
        status, out, seconds = _run_isolated_opencode(model, args, work, scratch, env, timeout)
    else:
        argv = ["opencode", "run", "--standalone", *args]
        status, out, seconds = _run(model, argv, work, env, timeout, scratch / "opencode.stderr.log")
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


def _run_isolated_opencode(
    model: Model, args: list[str], work: Path, scratch: Path, env: dict[str, str], timeout: float,
) -> tuple[str, str, float]:
    start = time.monotonic()
    env = dict(env, OPENCODE_PASSWORD=secrets.token_urlsafe(24))
    argv = ["opencode", "serve", "--hostname", "127.0.0.1", "--port", "0", "--stdio"]
    with (scratch / "opencode-server.log").open("wb") as log:
        server = subprocess.Popen(
            _argv(model, argv, env), cwd=work, env=env, stdin=subprocess.PIPE,
            stdout=subprocess.PIPE, stderr=log, start_new_session=True,
        )
        try:
            if not select.select([server.stdout], [], [], min(timeout, 30))[0]:
                raise TimeoutError("opencode private service did not report readiness")
            line = server.stdout.readline(8192)
            if not line:
                raise RuntimeError("opencode private service exited before reporting readiness")
            origin = json.loads(line)["url"]
            model.sandbox.allow_private_service(origin)
            status, out, _ = _run(
                model, ["opencode", "run", "--server", origin, *args], work, env,
                max(0, timeout - (time.monotonic() - start)), scratch / "opencode.stderr.log",
            )
            return status, out, time.monotonic() - start
        finally:
            _stop(server)
            server.stdin.close()
            server.stdout.close()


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
    env = _env(scratch, model, {"PI_CODING_AGENT_DIR": str(agent_dir), "PI_OFFLINE": "1"})
    argv = [
        "pi", "-p", "--mode", "json", "--no-session",
        "--model", f"bench/{model.model}",
        "--no-extensions", "--no-skills", "--no-mcp", "--no-prompt-templates", "--no-context-files",
        task,
    ]
    status, out, seconds = _run(model, argv, work, env, timeout, scratch / "pi.stderr.log")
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


def run_hermes(task: str, work: Path, scratch: Path, model: Model, timeout: float) -> RunResult:
    home = scratch / "home"
    home.mkdir()
    profile = home / ".hermes"
    env = _env(scratch, model, {"HOME": str(home), "HERMES_HOME": str(profile), "HERMES_SAFE_MODE": "1"})
    private_origin = None
    if model.sandbox:
        # The managed worker inherits the gateway's profile and connects back to it.
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            port = listener.getsockname()[1]
        private_origin = f"http://127.0.0.1:{port}"
        profile.mkdir()
        (profile / "config.yaml").write_text(json.dumps({
            "webapp": {"enabled": True, "host": "127.0.0.1", "port": port},
        }))
        model.sandbox.allow_private_service(private_origin)
    argv = [
        "hermes", "chat", "--safe-mode", "--yolo", "--oneshot", "--format", "stream-json",
        "--provider", "custom", "--base-url", model.base_url, f"--api-key={env[model.key_env]}",
        "--model", model.model, "--query", task,
    ]
    start = time.monotonic()
    deadline = start + timeout
    with (scratch / "hermes-gateway.log").open("wb") as log:
        gateway = subprocess.Popen(
            _argv(model, ["hermes", "gateway", "run", "--no-supervise"], env),
            cwd=work, env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=log, start_new_session=True,
        )
        try:
            startup_deadline = min(deadline, start + 60)
            while not (profile / "gateway.sock").is_socket():
                if gateway.poll() is not None:
                    return RunResult(exit=f"exit {gateway.returncode}", seconds=time.monotonic() - start,
                                     error="Hermes gateway exited before opening its socket")
                if time.monotonic() >= startup_deadline:
                    return RunResult(exit="timeout", seconds=time.monotonic() - start,
                                     error="Hermes gateway did not open its socket")
                time.sleep(0.1)
            if private_origin and _hermes_service(profile / "gateway.sock", startup_deadline) != private_origin:
                return RunResult(exit="error", seconds=time.monotonic() - start,
                                 error="Hermes did not bind the isolated worker port")
            status, out, _ = _run(model, argv, work, env, max(0, deadline - time.monotonic()), scratch / "hermes.stderr.log")
            seconds = time.monotonic() - start
        finally:
            _stop(gateway)
    (scratch / "hermes.stdout.jsonl").write_text(out)
    result = RunResult(exit=status, seconds=seconds)
    for event in _jsonl(out):
        kind = event.get("type")
        if kind == "tool_use":
            result.tool_calls += 1
        elif kind == "result":
            tokens = event.get("tokens") or {}
            result.input_tokens = int(tokens.get("input", 0))
            result.output_tokens = int(tokens.get("output", 0))
            result.reply = event.get("text", "")
            result.error = str(event.get("error") or "")[:500]
            if event.get("exit_code") and result.exit == "ok":
                result.exit = f"exit {event['exit_code']}"
    return result


def _hermes_service(path: Path, deadline: float) -> str:
    while time.monotonic() < deadline:
        try:
            control = _Socket(path)
        except (FileNotFoundError, ConnectionRefusedError):
            time.sleep(0.1)
            continue
        with control.sock:
            control.sock.sendall(b'{"protocol":1,"verb":"identify","id":1}\n')
            result = (control.read(deadline) or {}).get("result") or {}
        if result.get("state") == "ready":
            return result["api_origin"]
        time.sleep(0.1)
    raise TimeoutError("Hermes private service did not report readiness")


def run_deepseek_harness(task: str, work: Path, scratch: Path, model: Model, timeout: float) -> RunResult:
    home = scratch / "home"
    home.mkdir()
    env = _env(scratch, model, {"HOME": str(home), "DSH_HOME": str(home / ".dsh")})
    patch = scratch / "dsh-bench.patch.yml"
    disabled = [
        "agent-instructions", "llm-deepseek", "llm-deepseek-account", "plugin-manager",
        "mcp-resources", "session-log-deepseek", "tool-skill", "upstream-skills",
    ]
    patch.write_text(json.dumps([
        *({"id": name, "disabled": True} for name in disabled),
        {"id": "agent-default-model", "config": {"provider": "bench", "model": model.model}},
        {"id": "llm-pi-ai", "config": {"providers": {"bench": {
            "api": "openai-completions",
            "apiKeyEnv": model.key_env,
            "baseURL": model.base_url,
            "compat": {"thinkingFormat": "deepseek"},
            "models": [{"id": model.model, "contextWindow": model.context_window, "maxTokens": 16384}],
        }}}},
    ]))
    argv = [
        "dsh", "headless", "--patch", str(patch), "--json",
        "--permission-mode", "workspace-write", "--approval-policy", "never", "--", task,
    ]
    status, out, seconds = _run(model, argv, work, env, timeout, scratch / "deepseek-harness.stderr.log")
    (scratch / "deepseek-harness.stdout.jsonl").write_text(out)
    result = RunResult(exit=status, seconds=seconds)
    for event in _jsonl(out):
        kind = event.get("type")
        if kind == "tool_call":
            result.tool_calls += 1
        elif kind == "status" and event.get("phase") == "step_end":
            usage = event.get("usage") or {}
            result.input_tokens += int(usage.get("inputTokens", 0))
            result.input_tokens += int(usage.get("cacheReadTokens", 0)) + int(usage.get("cacheWriteTokens", 0))
            result.output_tokens += int(usage.get("outputTokens", 0))
        elif kind == "final":
            result.reply = event.get("text", "")
            reason = event.get("reason") or {}
            if reason.get("kind") == "error":
                result.error = str(reason.get("error", reason))[:500]
                if result.exit == "ok":
                    result.exit = "error"
    return result
