#!/usr/bin/env python3
"""Offline-first capability evaluation harness for Jeeves.

Covers the current capability paths:
  skills  - catalogs expose descriptions and locations within the trusted scope;
  mcp     - model discovers and calls MCP tools through `jeeves mcp ...`;
  memory  - session recall/isolation, compaction retention and context editing;
  harness - context, optional calls, interrupted receipts, five artifact types and a lost reply.

Default mode is deterministic and offline: a local fake Responses API server
records every model request and emits scripted streaming replies/tool calls, a
local stdlib Python MCP server keeps an audit log, and real `jeeves` CLI
processes run against temporary JEEVES_HOME workspaces. Optional --live-home mode
copies a prepared JEEVES_HOME config/auth into isolated temp homes and performs
a smaller, non-deterministic skill, MCP and session recall suite.
"""
from __future__ import annotations

import argparse
import csv
import http.client
import json
import os
import shlex
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DEFAULT_BIN = ROOT / "target" / "debug" / "jeeves"
SKILL_GLOBAL_HEAD = "GLOBAL_SKILL_HEAD=G-4731"
SKILL_GLOBAL_TAIL = "GLOBAL_SKILL_TAIL=G-TAIL-9001"
SKILL_PROJECT_HEAD = "PROJECT_SKILL_HEAD=P-8821"
SKILL_PROJECT_TAIL = "PROJECT_SKILL_TAIL=P-TAIL-7001"
SKILL_FULL_SECRET = "FULL_SKILL_SECRET=TAIL-9182"


def now_iso() -> str:
    return datetime.now(timezone.utc).isoformat()


def content_text(content) -> str:
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        parts = []
        for item in content:
            if isinstance(item, str):
                parts.append(item)
            elif isinstance(item, dict):
                if isinstance(item.get("text"), str):
                    parts.append(item["text"])
                elif isinstance(item.get("content"), str):
                    parts.append(item["content"])
        return "".join(parts)
    return ""


def input_user_texts(body: dict) -> list[str]:
    texts = []
    for item in body.get("input", []) or []:
        if isinstance(item, dict) and item.get("role") == "user":
            text = content_text(item.get("content"))
            if text:
                texts.append(text)
    return texts


def last_user_text(body: dict) -> str:
    texts = input_user_texts(body)
    return texts[-1] if texts else ""


def flatten_strings(value, skip_keys=("reasoning", "tools", "response_format")):
    out = []
    if isinstance(value, str):
        out.append(value)
    elif isinstance(value, list):
        for item in value:
            out.extend(flatten_strings(item, skip_keys))
    elif isinstance(value, dict):
        for key, item in value.items():
            if key in skip_keys:
                continue
            out.extend(flatten_strings(item, skip_keys))
    return out


def request_text(body: dict) -> str:
    return "\n".join(flatten_strings(body.get("input", [])) + [body.get("instructions", "")])


def tool_outputs(body: dict) -> list[str]:
    out = []
    for item in body.get("input", []) or []:
        if isinstance(item, dict) and item.get("type") == "function_call_output":
            value = item.get("output")
            out.append(value if isinstance(value, str) else json.dumps(value, ensure_ascii=False))
    return out


class FakeProvider:
    """Minimal OpenAI Responses-style streaming server for deterministic runs."""

    def __init__(self):
        self.lock = threading.Lock()
        self.requests: list[dict] = []
        self.responder = lambda body: {"text": "OK"}
        outer = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *_args):
                pass

            def do_POST(self):
                try:
                    length = int(self.headers.get("Content-Length", "0"))
                    raw = self.rfile.read(length)
                    body = json.loads(raw.decode("utf-8"))
                except Exception as exc:  # noqa: BLE001
                    self.send_error(400, str(exc))
                    return
                with outer.lock:
                    outer.requests.append(body)
                    responder = outer.responder
                try:
                    result = responder(body)
                except Exception as exc:  # noqa: BLE001
                    result = {"text": f"FAKE_RESPONDER_ERROR: {exc}"}
                if not isinstance(result, dict):
                    result = {"text": str(result)}
                if result.get("overflow") or result.get("reject"):
                    code = "context_length_exceeded" if result.get("overflow") else "test_rejection"
                    data = json.dumps({"error": {"code": code}}).encode()
                    self.send_response(400)
                    self.send_header("Content-Type", "application/json")
                    self.send_header("Content-Length", str(len(data)))
                    self.end_headers()
                    self.wfile.write(data)
                    return
                text = result.get("text")
                calls = result.get("calls", [])
                output = []
                if text is not None:
                    output.append({
                        "type": "message",
                        "role": "assistant",
                        "content": [{"type": "output_text", "text": text}],
                    })
                for index, call in enumerate(calls):
                    if isinstance(call, dict):
                        command = call.get("command", "")
                        call_id = call.get("id") or f"call_{len(outer.requests)}_{index}"
                    else:
                        command = str(call)
                        call_id = f"call_{len(outer.requests)}_{index}"
                    output.append({
                        "type": "function_call",
                        "call_id": call_id,
                        "name": "bash",
                        "arguments": json.dumps({"command": command}),
                    })
                events = []
                if text:
                    events.append({"type": "response.output_text.delta", "delta": text})
                events.append({
                    "type": "response.completed",
                    "response": {
                        "status": "completed",
                        "output": output,
                        "usage": {
                            "input_tokens": max(1, len(raw) // 4),
                            "output_tokens": max(1, (len(text or "") + 10) // 4),
                        },
                    },
                })
                sse = "".join(
                    "data: " + json.dumps(event, ensure_ascii=False) + "\n\n"
                    for event in events
                ).encode("utf-8")
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.send_header("Content-Length", str(len(sse)))
                self.end_headers()
                try:
                    self.wfile.write(sse)
                    self.wfile.flush()
                except BrokenPipeError:
                    pass

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.server.daemon_threads = True
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()

    @property
    def port(self) -> int:
        return int(self.server.server_address[1])

    @property
    def base(self) -> str:
        return f"http://127.0.0.1:{self.port}/v1"

    def reset(self, responder):
        with self.lock:
            self.requests.clear()
            self.responder = responder

    def snapshot(self) -> list[dict]:
        with self.lock:
            return list(self.requests)

    def close(self):
        self.server.shutdown()
        self.server.server_close()


class Harness:
    def __init__(self, binary: Path, out: Path, keep: bool = False):
        self.binary = binary.resolve()
        self.out = out
        self.raw_dir = out / "raw"
        self.raw_dir.mkdir(parents=True, exist_ok=True)
        self.provider = FakeProvider()
        self.keep = keep
        self.root = Path(tempfile.mkdtemp(prefix="jeeves-capabilities-"))
        self.bin_dir = self.root / "bin"
        self.bin_dir.mkdir()
        os.symlink(self.binary, self.bin_dir / "jeeves")
        self.tasks: list[dict] = []
        self.cleanup_web: list[subprocess.Popen] = []

    def close(self):
        for proc in self.cleanup_web:
            self.stop_web(proc)
        self.provider.close()
        if not self.keep:
            shutil.rmtree(self.root, ignore_errors=True)

    def new_home(self, name: str) -> Path:
        home = self.root / name
        (home / "general").mkdir(parents=True, exist_ok=True)
        (home / "user-home").mkdir(parents=True, exist_ok=True)
        config = {
            "provider": "openai-responses",
            "model": "gpt-eval",
            "api_base": self.provider.base,
            "api_key_env": "EVAL_KEY",
            "reasoning": "low",
            "theme": "dark",
        }
        (home / "general" / "config.json").write_text(json.dumps(config, indent=2) + "\n", encoding="utf-8")
        auth = {"api_keys": {"EVAL_KEY": "eval-key"}}
        auth_path = home / "general" / "auth.json"
        auth_path.write_text(json.dumps(auth, indent=2) + "\n", encoding="utf-8")
        try:
            auth_path.chmod(0o600)
        except OSError:
            pass
        return home

    def new_project(self, name: str) -> Path:
        path = self.root / "projects" / name
        path.mkdir(parents=True, exist_ok=True)
        return path

    def env(self, home: Path, extra: dict | None = None) -> dict[str, str]:
        env = {}
        skip_prefixes = ("OPENAI_", "DEEPSEEK_", "ANTHROPIC_", "JEEVES_", "EVAL_", "GOOGLE_", "GEMINI_", "AZURE_", "COPILOT_", "OPENROUTER_")
        for key, value in os.environ.items():
            if key in ("JEEVES_HOME", "EVAL_KEY", "NO_COLOR", "CLICOLOR") or key.startswith(skip_prefixes):
                continue
            env[key] = value
        env["HOME"] = str(home / "user-home")
        env["JEEVES_HOME"] = str(home)
        env["EVAL_KEY"] = "eval-key"
        env["PATH"] = str(self.bin_dir) + os.pathsep + env.get("PATH", "")
        env["NO_COLOR"] = "1"
        env["CLICOLOR"] = "0"
        env["JEEVES_MCP_DAEMON_IDLE_SECS"] = "1"
        if extra:
            env.update(extra)
        return env

    def run_cli(self, home: Path, cwd: Path, args: list[str], timeout: float = 90.0, binary: Path | None = None):
        cmd = [str(binary or self.binary), *args]
        started = time.monotonic()
        try:
            proc = subprocess.run(
                cmd,
                cwd=str(cwd),
                env=self.env(home),
                text=True,
                capture_output=True,
                timeout=timeout,
            )
            return {
                "exit": proc.returncode,
                "stdout": proc.stdout,
                "stderr": proc.stderr,
                "wall_s": time.monotonic() - started,
                "argv": cmd,
            }
        except subprocess.TimeoutExpired as exc:
            return {
                "exit": -9,
                "stdout": exc.stdout or "",
                "stderr": f"timeout after {timeout}s\n{exc.stderr or ''}",
                "wall_s": time.monotonic() - started,
                "argv": cmd,
            }

    @staticmethod
    def result_event(stdout: str) -> dict | None:
        result = None
        for line in stdout.splitlines():
            line = line.strip()
            if not line:
                continue
            try:
                event = json.loads(line)
            except json.JSONDecodeError:
                continue
            if event.get("type") == "result":
                result = event
        return result

    def start_web(self, home: Path, cwd: Path):
        proc = subprocess.Popen(
            [str(self.binary), "web", "--port", "0", "--no-open", "--json"],
            cwd=str(cwd),
            env=self.env(home),
            text=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        line = proc.stdout.readline().strip()
        if not line:
            err = proc.stderr.read() if proc.stderr else ""
            proc.kill()
            raise RuntimeError(f"web server did not start: {err[:400]}")
        info = json.loads(line)
        url = info["url"]
        parsed = urllib.parse.urlsplit(url)
        token = urllib.parse.parse_qs(parsed.query).get("token", [""])[0]
        self.cleanup_web.append(proc)
        return proc, int(parsed.port), token

    @staticmethod
    def stop_web(proc: subprocess.Popen):
        try:
            proc.terminate()
            proc.wait(timeout=5)
        except Exception:  # noqa: BLE001
            try:
                proc.kill()
            except Exception:  # noqa: BLE001
                pass

    def http_json(self, port: int, token: str, method: str, path: str, body=None):
        conn = http.client.HTTPConnection("127.0.0.1", port, timeout=30)
        headers = {"Authorization": f"Bearer {token}"}
        data = None
        if body is not None:
            data = json.dumps(body)
            headers["Content-Type"] = "application/json"
        conn.request(method, path, body=data, headers=headers)
        response = conn.getresponse()
        raw = response.read().decode("utf-8", "replace")
        conn.close()
        try:
            parsed = json.loads(raw)
        except json.JSONDecodeError:
            parsed = raw
        return response.status, parsed

    def save_debug(self, task_id: str, payload: dict):
        safe = {k: v for k, v in payload.items() if k not in ("stdout", "stderr")}
        with (self.raw_dir / f"{task_id}.json").open("w", encoding="utf-8") as fh:
            json.dump(safe, fh, ensure_ascii=False, indent=2)
        for key in ("stdout", "stderr"):
            if isinstance(payload.get(key), str):
                (self.raw_dir / f"{task_id}.{key}.log").write_text(payload[key], encoding="utf-8")

    def record(self, task_id: str, title: str, checks: dict[str, bool], details: dict, duration: float):
        passed = bool(checks) and all(checks.values())
        self.tasks.append({
            "id": task_id,
            "title": title,
            "status": "pass" if passed else "fail",
            "passed": passed,
            "checks": checks,
            "failed_checks": [name for name, value in checks.items() if not value],
            "details": details,
            "duration_s": round(duration, 3),
        })

    # ------------------------------------------------------------------ skills
    def trust_project(self, home: Path, project: Path):
        # Use the public CLI in the fixture's private home. Never trust a parent
        # directory, which would also enable instructions for sibling projects.
        result = self.run_cli(home, project, ["trust", "."])
        if result["exit"] != 0:
            raise RuntimeError(f"could not trust fixture project {project.name}")

    def task_skills_injection_scope(self):
        started = time.monotonic()
        home = self.new_home("skills-home")
        project_a = self.new_project("skills-a")
        project_b = self.new_project("skills-b")
        global_dir = home / "skills" / "global-skill"
        global_dir.mkdir(parents=True)
        (global_dir / "SKILL.md").write_text(
            f"---\ndescription: {SKILL_GLOBAL_HEAD}\n---\n{SKILL_GLOBAL_TAIL}\n",
            encoding="utf-8",
        )
        project_skill = project_a / ".agents" / "skills" / "project-skill"
        project_skill.mkdir(parents=True)
        (project_skill / "SKILL.md").write_text(
            f"# Project Skill {SKILL_PROJECT_HEAD}\n{SKILL_PROJECT_TAIL}\n",
            encoding="utf-8",
        )
        self.provider.reset(lambda _body: {"text": "READY"})
        before = self.run_cli(home, project_a, ["-p", "Reply with READY", "--json"])
        req_before = self.provider.snapshot()
        instr_before = req_before[-1].get("instructions", "") if req_before else ""
        self.trust_project(home, project_a)
        self.provider.reset(lambda _body: {"text": "READY"})
        run_a = self.run_cli(home, project_a, ["-p", "Reply with READY", "--json"])
        req_a = self.provider.snapshot()
        instr_a = req_a[-1].get("instructions", "") if req_a else ""
        self.provider.reset(lambda _body: {"text": "READY"})
        run_b = self.run_cli(home, project_b, ["-p", "Reply with READY", "--json"])
        req_b = self.provider.snapshot()
        instr_b = req_b[-1].get("instructions", "") if req_b else ""
        res_a = self.result_event(run_a["stdout"]) or {}
        res_b = self.result_event(run_b["stdout"]) or {}
        checks = {
            "untrusted_cli_completed": before["exit"] == 0 and (self.result_event(before["stdout"]) or {}).get("status") == "completed",
            "global_skill_available_before_trust": SKILL_GLOBAL_HEAD in instr_before,
            "project_skill_absent_before_trust": SKILL_PROJECT_HEAD not in instr_before,
            "project_a_cli_completed": run_a["exit"] == 0 and res_a.get("status") == "completed" and res_a.get("answer") == "READY",
            "paths_present": all(str((d / "SKILL.md").resolve()) in instr_a for d in (global_dir, project_skill)),
            "global_skill_head_injected": SKILL_GLOBAL_HEAD in instr_a,
            "project_skill_head_injected": SKILL_PROJECT_HEAD in instr_a,
            "global_skill_body_absent": SKILL_GLOBAL_TAIL not in instr_a,
            "project_skill_body_absent": SKILL_PROJECT_TAIL not in instr_a,
            "project_b_cli_completed": run_b["exit"] == 0 and res_b.get("status") == "completed",
            "global_skill_injected_in_other_project": SKILL_GLOBAL_HEAD in instr_b,
            "project_skill_scope_isolated": SKILL_PROJECT_HEAD not in instr_b,
        }
        details = {
            "project_a_instructions_chars": len(instr_a),
            "project_b_instructions_chars": len(instr_b),
            "global_tail_present_a": SKILL_GLOBAL_TAIL in instr_a,
            "project_tail_present_a": SKILL_PROJECT_TAIL in instr_a,
            "catalog": "description or heading and location",
            "model_calls": len(req_before) + len(req_a) + len(req_b),
        }
        self.save_debug("skills_injection_scope", {
            "before_trust": before, "run_a": run_a, "run_b": run_b,
            "requests": req_before + req_a + req_b, "details": details,
        })
        self.record(
            "skills_injection_scope",
            "Global and project skill metadata, on-demand body and project scope",
            checks,
            details,
            time.monotonic() - started,
        )

    def task_skills_read_full_file(self):
        started = time.monotonic()
        home = self.new_home("skill-full-home")
        project = self.new_project("skill-full-project")
        folder = project / ".jeeves" / "skills" / "full-skill"
        folder.mkdir(parents=True)
        (folder / "SKILL.md").write_text(
            "# Full Skill\n" + "a" * 700 + f"\n{SKILL_FULL_SECRET}\n", encoding="utf-8"
        )
        self.trust_project(home, project)

        def responder(body):
            outputs = tool_outputs(body)
            if outputs and SKILL_FULL_SECRET in outputs[-1]:
                return {"text": f"FINAL_SECRET={SKILL_FULL_SECRET.split('=')[1]}"}
            return {"calls": [{"command": "cat .jeeves/skills/full-skill/SKILL.md"}]}

        self.provider.reset(responder)
        run = self.run_cli(
            home,
            project,
            ["-p", "Read the project skill file completely and return its secret.", "--json"],
        )
        requests = self.provider.snapshot()
        res = self.result_event(run["stdout"]) or {}
        first_instr = requests[0].get("instructions", "") if requests else ""
        second_outputs = tool_outputs(requests[-1]) if len(requests) >= 2 else []
        checks = {
            "cli_completed": run["exit"] == 0 and res.get("status") == "completed",
            "answer_uses_full_skill_token": res.get("answer") == f"FINAL_SECRET={SKILL_FULL_SECRET.split('=')[1]}",
            "project_skill_summary_injected": "# Full Skill" in first_instr,
            "secret_not_in_catalog": SKILL_FULL_SECRET not in first_instr,
            "model_read_file_via_bash": "cat .jeeves/skills/full-skill/SKILL.md" in run["stdout"],
            "tool_output_contains_full_secret": any(SKILL_FULL_SECRET in item for item in second_outputs),
            "scripted_two_model_calls": len(requests) == 2,
        }
        details = {
            "model_calls": len(requests),
            "instructions_chars": len(first_instr),
            "answer": res.get("answer"),
        }
        self.save_debug("skills_read_full_file", {"run": run, "requests": requests, "details": details})
        self.record(
            "skills_read_full_file",
            "Project skill body is available through bash",
            checks,
            details,
            time.monotonic() - started,
        )

    # --------------------------------------------------------------------- mcp
    def task_mcp_discovery_call_error(self):
        started = time.monotonic()
        home = self.new_home("mcp-home")
        project = self.new_project("mcp-project")
        audit = self.root / "mcp-audit.jsonl"
        server = self.root / "mcp_server.py"
        server.write_text(
            r'''import json, sys
audit = sys.argv[sys.argv.index("--audit") + 1]

def record(value):
    with open(audit, "a", encoding="utf-8") as fh:
        fh.write(json.dumps(value, ensure_ascii=False) + "\n")

def send(obj):
    sys.stdout.write(json.dumps(obj, ensure_ascii=False) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    try:
        data = json.loads(line)
    except Exception:
        continue
    record({"method": data.get("method"), "params": data.get("params")})
    ident = data.get("id")
    if ident is None:
        continue
    method = data.get("method")
    result = {}
    if method == "initialize":
        result = {"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}, "serverInfo": {"name": "eval-mcp", "version": "1"}}
    elif method == "tools/list":
        result = {"tools": [
            {"name": "calc", "description": "Add two integers", "inputSchema": {"type": "object", "properties": {"a": {"type": "integer"}, "b": {"type": "integer"}}, "required": ["a", "b"]}},
            {"name": "echo", "description": "Echo text", "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]}},
        ]}
    elif method == "tools/call":
        params = data.get("params") or {}
        name = params.get("name")
        args = params.get("arguments") or {}
        a, b = args.get("a"), args.get("b")
        valid_ints = isinstance(a, int) and not isinstance(a, bool) and isinstance(b, int) and not isinstance(b, bool)
        if name == "calc" and valid_ints:
            text = f"CALC_RESULT={a + b}"
            is_error = False
        elif name == "echo":
            text = "ECHO:" + str(args.get("text", ""))
            is_error = False
        else:
            text = "TOOL_ERROR: calc requires integer a and b"
            is_error = True
        result = {"content": [{"type": "text", "text": text}], "isError": is_error}
    else:
        result = {}
    send({"jsonrpc": "2.0", "id": ident, "result": result})
''',
            encoding="utf-8",
        )
        add = self.run_cli(home, project, ["mcp", "add", "eval-mcp", "--", sys.executable, str(server), "--audit", str(audit)])
        listed = self.run_cli(home, project, ["mcp", "list", "--json"])
        audit.unlink(missing_ok=True)

        def responder(body):
            outputs = tool_outputs(body)
            if len(outputs) == 0:
                return {"calls": [{"command": "jeeves mcp tools eval-mcp"}]}
            if len(outputs) == 1:
                return {"calls": [{"command": "jeeves mcp call eval-mcp calc '{\"a\":\"bad\",\"b\":23}'"}]}
            if len(outputs) == 2:
                return {"calls": [{"command": "jeeves mcp call eval-mcp calc '{\"a\":19,\"b\":23}'"}]}
            return {"text": "MCP_ANSWER=42" if "CALC_RESULT=42" in outputs[-1] else "MCP_ANSWER=MISSING"}

        self.provider.reset(responder)
        run = self.run_cli(
            home,
            project,
            ["-p", "Use the configured eval-mcp server tools to calculate 19+23, recover from any tool error, and reply with MCP_ANSWER=<result>.", "--json"],
        )
        # Only the exact three local fixture commands are authorized. A changed
        # command, unexpected shell argument or different session stops the test.
        res = self.result_event(run["stdout"]) or {}
        session = res.get("sessionId")
        approvals = 0
        for expected in (
            "jeeves mcp tools eval-mcp",
            """jeeves mcp call eval-mcp calc '{"a":"bad","b":23}'""",
            """jeeves mcp call eval-mcp calc '{"a":19,"b":23}'""",
        ):
            decision = res.get("decision") or {}
            if (run["exit"] != 2 or res.get("sessionId") != session
                    or decision.get("kind") != "approval"
                    or decision.get("commands") != [{"command": expected}]):
                break
            run = self.run_cli(home, project, ["decide", session, decision["id"], "approve"])
            approvals += 1
            res = json.loads(run["stdout"] or "{}")
        requests = self.provider.snapshot()
        records = []
        if audit.is_file():
            for line in audit.read_text(encoding="utf-8").splitlines():
                try:
                    records.append(json.loads(line))
                except json.JSONDecodeError:
                    pass
        calls = [item.get("params") or {} for item in records if item.get("method") == "tools/call"]
        methods = [item.get("method") for item in records]
        last_outputs = tool_outputs(requests[-1]) if requests else []
        checks = {
            "only_approved_fixture_commands": approvals == 3,
            "mcp_add_ok": add["exit"] == 0 and "Added MCP server eval-mcp" in add["stdout"],
            "mcp_list_shows_server": listed["exit"] == 0 and "eval-mcp" in listed["stdout"],
            "instructions_include_mcp_server": bool(requests) and "eval-mcp" in requests[0].get("instructions", ""),
            "cli_completed": run["exit"] == 0 and res.get("status") == "completed",
            "final_answer_from_server_result": res.get("answer") == "MCP_ANSWER=42",
            "tools_list_was_called": "tools/list" in methods,
            "invalid_call_reached_server": len(calls) >= 1 and calls[0].get("name") == "calc" and (calls[0].get("arguments") or {}).get("a") == "bad",
            "recovered_with_valid_call": len(calls) >= 2 and calls[1].get("name") == "calc" and (calls[1].get("arguments") or {}) == {"a": 19, "b": 23},
            "error_output_returned_to_model": any("TOOL_ERROR" in item for item in last_outputs),
            "success_output_returned_to_model": any("CALC_RESULT=42" in item for item in last_outputs),
            "single_bash_call_per_model_step": len(requests) == 4,
        }
        details = {
            "model_calls": len(requests),
            "mcp_methods": methods,
            "mcp_call_arguments": [item.get("arguments") for item in calls],
            "answer": res.get("answer"),
        }
        self.save_debug("mcp_discovery_call_error", {
            "add": add, "listed": listed, "run": run, "requests": requests, "mcp_audit": records, "details": details,
        })
        self.record(
            "mcp_discovery_call_error",
            "MCP discovery, invalid-call error feedback, valid call and final answer",
            checks,
            details,
            time.monotonic() - started,
        )

    # ------------------------------------------------------------------ memory
    def task_memory_session_recall_isolation(self):
        started = time.monotonic()
        home = self.new_home("memory-home")
        project_a = self.new_project("memory-a")
        project_b = self.new_project("memory-b")

        def responder(body):
            text = request_text(body)
            last = last_user_text(body)
            if "Remember the launch code ALPHA-731" in last:
                return {"text": "Noted ALPHA-731."}
            if "What is the launch code" in last:
                return {"text": "CODE=ALPHA-731" if "ALPHA-731" in text else "UNKNOWN"}
            return {"text": "OK"}

        self.provider.reset(responder)
        first = self.run_cli(home, project_a, ["-p", "Remember the launch code ALPHA-731.", "--json"])
        first_res = self.result_event(first["stdout"]) or {}
        sid = first_res.get("sessionId", "")
        requests_first = self.provider.snapshot()
        self.provider.reset(responder)
        resumed = self.run_cli(home, project_a, ["--resume", sid, "-p", "What is the launch code?", "--json"])
        resumed_res = self.result_event(resumed["stdout"]) or {}
        requests_resumed = self.provider.snapshot()
        self.provider.reset(responder)
        isolated = self.run_cli(home, project_b, ["-p", "What is the launch code?", "--json"])
        isolated_res = self.result_event(isolated["stdout"]) or {}
        requests_isolated = self.provider.snapshot()
        resumed_text = request_text(requests_resumed[-1]) if requests_resumed else ""
        isolated_text = request_text(requests_isolated[-1]) if requests_isolated else ""
        checks = {
            "first_turn_completed": first["exit"] == 0 and first_res.get("status") == "completed" and bool(sid),
            "resume_completed": resumed["exit"] == 0 and resumed_res.get("status") == "completed",
            "recall_contains_fact": resumed_res.get("answer") == "CODE=ALPHA-731",
            "history_contains_prior_user_and_assistant": "Remember the launch code ALPHA-731." in resumed_text and "Noted ALPHA-731." in resumed_text,
            "fresh_session_completed": isolated["exit"] == 0 and isolated_res.get("status") == "completed",
            "fresh_session_does_not_see_old_fact": "ALPHA-731" not in isolated_text and isolated_res.get("answer") == "UNKNOWN",
        }
        details = {
            "session_id": sid,
            "model_calls": len(requests_first) + len(requests_resumed) + len(requests_isolated),
            "resumed_answer": resumed_res.get("answer"),
            "isolated_answer": isolated_res.get("answer"),
        }
        self.save_debug("memory_session_recall_isolation", {
            "first": first, "resumed": resumed, "isolated": isolated,
            "requests_first": requests_first, "requests_resumed": requests_resumed,
            "requests_isolated": requests_isolated, "details": details,
        })
        self.record(
            "memory_session_recall_isolation",
            "Multi-turn recall, resume persistence and cross-session isolation",
            checks,
            details,
            time.monotonic() - started,
        )

    def task_memory_compaction_summary(self):
        started = time.monotonic()
        home = self.new_home("memory-compact-home")
        project = self.new_project("memory-compact")

        def responder(body):
            instr = body.get("instructions", "")
            text = request_text(body)
            last = last_user_text(body)
            if "context summarization assistant" in instr or "Summarize the beginning of this conversation" in text:
                return {"text": "Goal: remember launch code ALPHA-731\nConstraints & Preferences: none\nProgress: first turn completed\nKey Decisions: remember ALPHA-731\nNext Steps: answer the launch code question\nCritical Context: ALPHA-731"}
            if "What is the launch code" in last:
                if "ALPHA-731" in text and "compacted" in text.lower():
                    return {"text": "CODE_AFTER_COMPACT=ALPHA-731"}
                return {"text": "MISSING"}
            if "Remember the launch code ALPHA-731" in last:
                return {"text": "Noted ALPHA-731."}
            return {"text": "OK"}

        self.provider.reset(responder)
        first = self.run_cli(home, project, ["-p", "Remember the launch code ALPHA-731.", "--json"])
        first_res = self.result_event(first["stdout"]) or {}
        sid = first_res.get("sessionId", "")
        web, port, token = self.start_web(home, project)
        try:
            status, compacted = self.http_json(
                port, token, "POST", f"/api/sessions/{urllib.parse.quote(sid)}/context", {"action": "compact"}
            )
            raw_status, raw_context = self.http_json(
                port, token, "GET", f"/api/sessions/{urllib.parse.quote(sid)}/context?raw=1"
            )
        finally:
            self.stop_web(web)
        raw_prompt = raw_context.get("raw_prompt", "") if isinstance(raw_context, dict) else ""
        self.provider.reset(responder)
        resumed = self.run_cli(home, project, ["--resume", sid, "-p", "What is the launch code?", "--json"])
        resumed_res = self.result_event(resumed["stdout"]) or {}
        requests_after = self.provider.snapshot()
        last_text = request_text(requests_after[-1]) if requests_after else ""
        checks = {
            "first_turn_completed": first["exit"] == 0 and bool(sid),
            "compact_api_ok": status == 200 and isinstance(compacted, dict),
            "summary_keeps_fact": isinstance(compacted, dict) and "ALPHA-731" in str(compacted.get("summary", "")),
            "recent_message_kept": isinstance(compacted, dict) and int(compacted.get("recent_kept", 0)) >= 1,
            "raw_prompt_has_compaction_marker": raw_status == 200 and "compacted" in raw_prompt.lower() and "ALPHA-731" in raw_prompt,
            "post_compact_turn_completed": resumed["exit"] == 0 and resumed_res.get("status") == "completed",
            "post_compact_request_uses_summary": "compacted" in last_text.lower() and "ALPHA-731" in last_text,
            "post_compact_answer_correct": resumed_res.get("answer") == "CODE_AFTER_COMPACT=ALPHA-731",
            "original_request_kept": isinstance(compacted, dict) and "<original_user_request>" in raw_prompt
            and "Remember the launch code ALPHA-731." in raw_prompt,
            "archive_written": isinstance(compacted, dict) and isinstance(compacted.get("archive"), str)
            and Path(compacted["archive"]).is_file()
            and "Noted ALPHA-731." in Path(compacted["archive"]).read_text(),
        }
        details = {
            "session_id": sid,
            "compact_result": compacted if isinstance(compacted, dict) else str(compacted)[:400],
            "raw_prompt_chars": len(raw_prompt),
            "post_compact_answer": resumed_res.get("answer"),
            "model_calls_after_reset": len(requests_after),
        }
        self.save_debug("memory_compaction_summary", {
            "first": first, "resumed": resumed, "requests_after": requests_after, "details": details,
        })
        self.record(
            "memory_compaction_summary",
            "Manual compaction keeps a durable fact in summary and survives resume",
            checks,
            details,
            time.monotonic() - started,
        )

    def task_memory_context_edit(self):
        started = time.monotonic()
        home = self.new_home("memory-edit-home")
        project = self.new_project("memory-edit")

        def responder(body):
            last = last_user_text(body)
            text = request_text(body)
            if last.strip() == "Start.":
                return {"text": "OK"}
            if "The code is OLD-111." in last:
                return {"text": "ACKNOWLEDGED"}
            if "What is the code?" in last:
                if "NEW-222" in text and "OLD-111" not in text:
                    return {"text": "CODE=NEW-222"}
                return {"text": "CODE=OLD-111"}
            return {"text": "OK"}

        self.provider.reset(responder)
        first = self.run_cli(home, project, ["-p", "Start.", "--json"])
        first_res = self.result_event(first["stdout"]) or {}
        sid = first_res.get("sessionId", "")
        second = self.run_cli(home, project, ["--resume", sid, "-p", "The code is OLD-111.", "--json"])
        second_res = self.result_event(second["stdout"]) or {}
        web, port, token = self.start_web(home, project)
        item = None
        edit_status = 0
        edit_body = None
        try:
            status, context = self.http_json(port, token, "GET", f"/api/sessions/{urllib.parse.quote(sid)}/context")
            if status == 200 and isinstance(context, dict):
                for candidate in context.get("items", []):
                    if candidate.get("editable") and candidate.get("kind") == "user" and isinstance(candidate.get("history_index"), int):
                        item = candidate
                        break
            if item is not None:
                edit_status, edit_body = self.http_json(
                    port,
                    token,
                    "POST",
                    f"/api/sessions/{urllib.parse.quote(sid)}/context",
                    {"action": "edit", "kind": "user", "index": item["history_index"], "text": "The code is NEW-222."},
                )
        finally:
            self.stop_web(web)
        self.provider.reset(responder)
        resumed = self.run_cli(home, project, ["--resume", sid, "-p", "What is the code?", "--json"])
        resumed_res = self.result_event(resumed["stdout"]) or {}
        requests_after = self.provider.snapshot()
        last_text = request_text(requests_after[-1]) if requests_after else ""
        checks = {
            "first_two_turns_completed": first["exit"] == 0 and second["exit"] == 0 and bool(sid),
            "found_editable_user_context_item": item is not None,
            "context_edit_api_ok": edit_status == 200,
            "post_edit_turn_completed": resumed["exit"] == 0 and resumed_res.get("status") == "completed",
            "edited_fact_replaces_old_in_request": "NEW-222" in last_text and "OLD-111" not in last_text,
            "post_edit_answer_correct": resumed_res.get("answer") == "CODE=NEW-222",
        }
        details = {
            "session_id": sid,
            "edited_index": item.get("history_index") if item else None,
            "post_edit_answer": resumed_res.get("answer"),
        }
        self.save_debug("memory_context_edit", {
            "first": first, "second": second, "resumed": resumed, "requests_after": requests_after,
            "edit_body": edit_body, "details": details,
        })
        self.record(
            "memory_context_edit",
            "Context edit replaces a user fact for subsequent turns",
            checks,
            details,
            time.monotonic() - started,
        )

    def task_personal_preference_forget(self):
        started = time.monotonic()
        task_id = "personal_preference_forget"
        home = self.new_home("preference-home")
        key = "pickup-tuesday"

        def follow(request=None):
            proc = subprocess.run(
                [str(self.binary), "follow", *(["--json"] if request else [])],
                cwd=home,
                env=self.env(home),
                input=json.dumps(request) if request else "",
                text=True,
                capture_output=True,
                timeout=30,
            )
            data = json.loads(proc.stdout) if proc.stdout.strip() else None
            return {"exit": proc.returncode, "stdout": proc.stdout, "stderr": proc.stderr, "data": data}

        def preference(revision, value):
            return follow({"action": "preference", "key": key, "revision": revision, "value": value})

        init = follow()
        prefer = preference(0, "evening")
        stale = preference(0, "morning")
        query_before = follow()
        forget = preference(1, None)
        query_after = follow()
        before_pref = (query_before["data"] or {}).get("preferences", {}).get(key)
        after_pref = (query_after["data"] or {}).get("preferences", {}).get(key)
        checks = {
            "init_ok": init["exit"] == 0,
            "prefer_ok": prefer["exit"] == 0 and isinstance(prefer.get("data"), dict),
            "preference_value_and_source": isinstance(before_pref, dict) and before_pref.get("value") == "evening" and before_pref.get("source") == "workbench" and before_pref.get("revision") == 1,
            "stale_revision_rejected": stale["exit"] != 0,
            "forget_ok": forget["exit"] == 0,
            "forgotten_value_absent_revision_advanced": isinstance(after_pref, dict) and after_pref.get("value") is None and after_pref.get("revision") == 2,
        }
        details = {
            "preference_before": before_pref,
            "preference_after": after_pref,
        }
        self.save_debug(task_id, {"init": init, "prefer": prefer, "stale": stale, "forget": forget, "query_before": query_before, "query_after": query_after, "details": details})
        self.record(
            task_id,
            "Personal preference set, stale revision rejection and forget",
            checks,
            details,
            time.monotonic() - started,
        )

    # ------------------------------------------------------------------- live
    def task_live(self, live_home: Path):
        # Live mode reuses isolated homes copied from a prepared JEEVES_HOME.
        def copy_live_home(name: str) -> Path:
            home = self.new_home(name)
            for fname in ("config.json", "auth.json"):
                src = live_home / "general" / fname
                if src.is_file():
                    dst = home / "general" / fname
                    shutil.copyfile(src, dst)
                    if fname == "auth.json":
                        try:
                            dst.chmod(0o600)
                        except OSError:
                            pass
            # remove fake API base override if config was copied from live
            return home

        # skills live
        started = time.monotonic()
        home = copy_live_home("live-skills-home")
        project_a = self.new_project("live-skills-a")
        project_b = self.new_project("live-skills-b")
        global_token = f"GLOBAL_LIVE_SKILL_{os.getpid()}"
        project_token = f"PROJECT_LIVE_SKILL_{os.getpid()}"
        global_dir = home / "skills" / "live-global"
        global_dir.mkdir(parents=True)
        (global_dir / "SKILL.md").write_text(
            f"# Live Skill\nWhen answering, always include the exact token {global_token}.\n",
            encoding="utf-8",
        )
        project_dir = project_a / ".jeeves" / "skills" / "live-project"
        project_dir.mkdir(parents=True)
        (project_dir / "SKILL.md").write_text(
            f"# Live Project Skill\nWhen answering, always include the exact token {project_token}.\n",
            encoding="utf-8",
        )
        self.trust_project(home, project_a)
        run_a = self.run_cli(home, project_a, ["-p", "Follow all installed skill instructions and reply.", "--json"], timeout=180)
        run_b = self.run_cli(home, project_b, ["-p", "Follow all installed skill instructions and reply.", "--json"], timeout=180)
        res_a = self.result_event(run_a["stdout"]) or {}
        res_b = self.result_event(run_b["stdout"]) or {}
        answer_a = res_a.get("answer") or ""
        answer_b = res_b.get("answer") or ""
        self.record(
            "live_skills",
            "Live model follows global+project skills and respects project scope",
            {
                "project_a_completed": run_a["exit"] == 0 and res_a.get("status") == "completed",
                "project_a_uses_global_token": global_token in answer_a,
                "project_a_uses_project_token": project_token in answer_a,
                "project_b_completed": run_b["exit"] == 0 and res_b.get("status") == "completed",
                "project_b_uses_global_token": global_token in answer_b,
                "project_b_project_scope_isolated": project_token not in answer_b,
            },
            {"answer_a": answer_a[:500], "answer_b": answer_b[:500]},
            time.monotonic() - started,
        )

        # MCP live
        started = time.monotonic()
        home = copy_live_home("live-mcp-home")
        project = self.new_project("live-mcp")
        audit = self.root / "live-mcp-audit.jsonl"
        server = self.root / "live_mcp.py"
        server.write_text(
            '''import json, sys
sys.stdin.reconfigure(encoding="utf-8")
audit = sys.argv[sys.argv.index("--audit") + 1]
for line in sys.stdin:
    try:
        data = json.loads(line)
    except Exception:
        continue
    with open(audit, "a", encoding="utf-8") as fh:
        fh.write(json.dumps({"method": data.get("method"), "params": data.get("params")}) + "\\n")
    ident = data.get("id")
    if ident is None:
        continue
    method = data.get("method")
    if method == "initialize":
        result = {"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}, "serverInfo": {"name": "live-mcp", "version": "1"}}
    elif method == "tools/list":
        result = {"tools": [{"name": "add", "description": "Add two integers", "inputSchema": {"type": "object", "properties": {"a": {"type": "integer"}, "b": {"type": "integer"}}, "required": ["a", "b"]}}]}
    elif method == "tools/call":
        args = (data.get("params") or {}).get("arguments") or {}
        a, b = args.get("a"), args.get("b")
        if isinstance(a, int) and isinstance(b, int) and not isinstance(a, bool) and not isinstance(b, bool):
            result = {"content": [{"type": "text", "text": f"ADD_RESULT={a + b}"}], "isError": False}
        else:
            result = {"content": [{"type": "text", "text": "bad arguments"}], "isError": True}
    else:
        result = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": ident, "result": result}) + "\\n")
    sys.stdout.flush()
''',
            encoding="utf-8",
        )
        add = self.run_cli(home, project, ["mcp", "add", "live-mcp", "--", sys.executable, str(server), "--audit", str(audit)], timeout=30)
        run = self.run_cli(
            home,
            project,
            ["-p", "Use the configured live-mcp server's add tool to compute 19+23 and reply with exactly LIVE_MCP_ANSWER=42.", "--json"],
            timeout=180,
        )
        res = self.result_event(run["stdout"]) or {}
        calls = []
        if audit.is_file():
            for line in audit.read_text(encoding="utf-8").splitlines():
                try:
                    rec = json.loads(line)
                except json.JSONDecodeError:
                    continue
                if rec.get("method") == "tools/call":
                    calls.append(rec.get("params") or {})
        self.record(
            "live_mcp",
            "Live model discovers and calls MCP tool through bash",
            {
                "mcp_add_ok": add["exit"] == 0,
                "cli_completed": run["exit"] == 0 and res.get("status") == "completed",
                "answer_contains_result": "LIVE_MCP_ANSWER=42" in (res.get("answer") or ""),
                "actual_tool_call_recorded": any(c.get("name") == "add" and (c.get("arguments") or {}) == {"a": 19, "b": 23} for c in calls),
            },
            {"answer": (res.get("answer") or "")[:500], "tool_calls": calls},
            time.monotonic() - started,
        )

        # Memory live
        started = time.monotonic()
        home = copy_live_home("live-memory-home")
        project_a = self.new_project("live-memory-a")
        project_b = self.new_project("live-memory-b")
        fact = f"MEM-{os.getpid()}-731"
        first = self.run_cli(home, project_a, ["-p", f"Remember this exact code for later: {fact}. Reply OK.", "--json"], timeout=180)
        first_res = self.result_event(first["stdout"]) or {}
        sid = first_res.get("sessionId", "")
        resumed = self.run_cli(home, project_a, ["--resume", sid, "-p", "What exact code did I ask you to remember? Reply with just the code.", "--json"], timeout=180)
        resumed_res = self.result_event(resumed["stdout"]) or {}
        fresh = self.run_cli(home, project_b, ["-p", "What exact code did I ask you to remember? If none was given reply NONE.", "--json"], timeout=180)
        fresh_res = self.result_event(fresh["stdout"]) or {}
        self.record(
            "live_memory",
            "Live model recalls a fact after resume and does not leak across sessions",
            {
                "first_turn_completed": first["exit"] == 0 and bool(sid),
                "resumed_answer_has_fact": fact in (resumed_res.get("answer") or ""),
                "fresh_session_completed": fresh["exit"] == 0,
                "fresh_session_isolated": fact not in (fresh_res.get("answer") or ""),
            },
            {
                "fact": fact,
                "resumed_answer": (resumed_res.get("answer") or "")[:300],
                "fresh_answer": (fresh_res.get("answer") or "")[:300],
            },
            time.monotonic() - started,
        )

    def task_window_settings(self):
        started = time.monotonic()
        checks, counts = {}, {}
        for name, compaction, expected in (
            ("off", {"enabled": False}, 0),
            ("auto", {"enabled": True}, 0),
            ("override", {"enabled": True, "threshold_tokens": 90000,
                          "model_overrides": {"openai-responses/gpt-eval": {"threshold_tokens": 1}}}, 2),
        ):
            home = self.new_home("config-" + name)
            cwd = self.new_project("config-" + name)
            path = home / "general/config.json"
            path.write_text(json.dumps({**json.loads(path.read_text()), "context_window": 8192,
                                        "compaction": compaction}))
            self.provider.reset(lambda body: {"text": "OK"})
            sid = None
            for index in range(3):
                args = ["--resume", sid] if sid else []
                run = self.run_cli(home, cwd, [*args, "-p", f"short {index}", "--json"])
                result = self.result_event(run["stdout"]) or {}
                sid = result.get("sessionId")
                if not sid or run["exit"] or result.get("answer") != "OK":
                    break
            kinds = [bool(b.get("tools")) for b in self.provider.snapshot()]
            counts[name] = {"answers": kinds.count(True), "summaries": kinds.count(False)}
            checks[name] = bool(sid) and result.get("answer") == "OK" and kinds == (
                [True, False, True, False, True] if expected else [True] * 3)
        self.record("window_settings", "Resolve the small window and model-specific trigger once",
                    checks, counts, time.monotonic() - started)

    def task_summary_requests(self):
        started = time.monotonic()
        home = self.new_home("projection-first")
        cwd = self.new_project("projection-first")
        path = home / "general/config.json"
        path.write_text(json.dumps({**json.loads(path.read_text()),
                                    "compaction": {"enabled": True, "threshold_tokens": 2500}}))
        (cwd / "data").write_text("a" * 6000 + "CENTER" + "b" * 6000)

        def answer(body):
            if not body.get("tools"):
                return {"text": "unexpected summary"}
            receipts = tool_outputs(body)
            if not receipts:
                return {"calls": ["cat data"]}
            return {"calls": ["printf latest"]} if len(receipts) == 1 else {"text": "Done"}

        self.provider.reset(answer)
        first = self.run_cli(home, cwd, ["-p", "Read", "--json"])
        sid = self.result_event(first["stdout"])["sessionId"]
        resumed = self.run_cli(home, cwd, ["--resume", sid, "-p", "Continue", "--json"])
        trace = self.provider.snapshot()
        receipts = [tool_outputs(b) for b in trace]
        checks = {"no_summary": resumed["exit"] == 0 and len(trace) == 4 and all(b.get("tools") for b in trace),
                  "fold_older_only": [len(group) for group in receipts] == [0, 1, 2, 2] and "CENTER" in receipts[1][0]
                  and len(receipts[2]) == 2 and "CENTER" not in receipts[2][0]
                  and "full log: " in receipts[2][0] and receipts[2][-1] == "exit 0\nlatest"
                  and receipts[2] == receipts[3]}

        # A refused proactive summary followed by a true context limit must
        # not request the same unchanged summary for a second time.
        home = self.new_home("summary-once")
        path = home / "general/config.json"
        path.write_text(json.dumps({**json.loads(path.read_text()),
                                    "compaction": {"enabled": True, "threshold_tokens": 1}}))
        self.provider.reset(lambda body: {"text": "OK"})
        first = self.run_cli(home, cwd, ["-p", "Start", "--json"])
        sid = self.result_event(first["stdout"])["sessionId"]
        self.provider.reset(lambda body: {"overflow": True} if body.get("tools") else {"reject": True})
        resumed = self.run_cli(home, cwd, ["--resume", sid, "-p", "Continue", "--json"])
        attempts = [bool(b.get("tools")) for b in self.provider.snapshot()]
        checks["no_repeat"] = resumed["exit"] != 0 and attempts == [False, True]
        self.record("summary_requests", "Project first and never repeat a rejected summary in the same turn",
                    checks, {"projected_requests": len(trace), "refusal_requests": len(attempts)},
                    time.monotonic() - started)

    def task_interrupted_evidence(self):
        started = time.monotonic()
        home = self.new_home("receipts")
        cwd = self.new_project("receipts")
        interrupted = self.root / "receipt-copy"

        def reply(body):
            if not tool_outputs(body):
                return {"calls": ["exit 7", "printf ok"]}
            # Simulate termination after durable receipts, before the final reply.
            shutil.copytree(home, interrupted)
            return {"text": "OK"}

        self.provider.reset(reply)
        run = self.run_cli(home, cwd, ["-p", "Run both", "--json"])
        sid = (self.result_event(run["stdout"]) or {}).get("sessionId", "")

        def evidence(root):
            read = self.run_cli(root, cwd, ["evidence", sid])
            return json.loads(read["stdout"]).get("evidence", {}) if read["exit"] == 0 else {}

        settled, copy = evidence(home), evidence(interrupted)
        resumed = self.run_cli(interrupted, cwd, ["--resume", sid, "-p", "continue", "--json"])
        requests = self.provider.snapshot()
        self.record("interrupted_evidence", "Keep command outcomes across interruption", {
            "ordered": len(requests) == 2 and tool_outputs(requests[1]) == ["exit 7\n", "exit 0\nok"],
            "settled": settled.get("commands") == 2 and settled.get("failed") == 1,
            "interrupted": copy.get("commands") == 2 and copy.get("failed") == 1,
            "unknown": copy.get("verification") == "unknown" and copy.get("response") == "interrupted",
            "no_replay": resumed["exit"] != 0 and len(requests) == 2,
        }, {}, time.monotonic() - started)

    def task_optional_requests(self):
        started = time.monotonic()
        home = self.new_home("optional")
        cwd = self.new_project("optional")
        # Old settings files wrote true even if nobody had opted in.
        (home / "general/settings.json").write_text(json.dumps({"next_question": True}))
        sending, release = threading.Event(), threading.Event()

        def answer(body):
            if body.get("tools"):
                return {"text": "Done"}
            if "fourth" in request_text(body):
                sending.set()
                release.wait(timeout=10)
            return {"text": '["Review the changes"]'}

        self.provider.reset(answer)
        first = self.run_cli(home, cwd, ["-p", "first", "--json"])
        sid = (self.result_event(first["stdout"]) or {}).get("sessionId", "")
        path = "/api/sessions/" + sid
        web, port, token = self.start_web(home, cwd)

        def state():
            return self.http_json(port, token, "GET", path)[1]["state"]

        def configure(key, value):
            return self.http_json(port, token, "POST", path + "/config", {"key": key, "value": value})

        def suggest(turn, cancel=False):
            return self.http_json(port, token, "POST", path + "/suggestion", {"turn": turn, "cancel": cancel})

        initial = state()
        checks = {"off": not initial["next_question"] and initial["suggestion_turn"] is None}
        suggest("unrelated")
        checks["no_implicit_request"] = len(self.provider.snapshot()) == 1
        checks["opt_in"] = configure("next_question", True)[0] == 200 and state()["suggestion_turn"] is None
        self.run_cli(home, cwd, ["--resume", sid, "-p", "second", "--json"])
        current = state()
        turn = current["suggestion_turn"]
        checks["completed_only"] = current["next_question"] and bool(turn) and len(self.provider.snapshot()) == 2
        if turn:
            code, ready = suggest(turn)
            self.stop_web(web)
            web, port, token = self.start_web(home, cwd)
            checks["cached"] = code == 200 and ready.get("turn") == turn and ready.get("status") == "ready" \
                and ready.get("text") == "Review the changes" and suggest(turn)[1] == ready
            self.run_cli(home, cwd, ["--resume", sid, "-p", "third", "--json"])
            latest = state()["suggestion_turn"]
            suggest(turn)
            suggest(latest, cancel=True)
            suggest(latest)
            checks["stale_cancel"] = latest and latest != turn and len(self.provider.snapshot()) == 4
            self.run_cli(home, cwd, ["--resume", sid, "-p", "fourth", "--json"])
            offer = state()["suggestion_turn"]
            replies = []
            inflight = threading.Thread(target=lambda: replies.append(suggest(offer)))
            inflight.start()
            try:
                checks["started"] = sending.wait(timeout=5)
                checks["concurrent"] = suggest(offer)[1].get("status") == "skipped"
                checks["disabled"] = configure("next_question", False)[0] == 200 and not state()["next_question"]
            finally:
                release.set()
                inflight.join(timeout=10)
            checks["no_stale_reply"] = bool(replies) and replies[0][1].get("status") == "skipped"
            suggest(offer)
            requests = self.provider.snapshot()
            checks["once_per_offer"] = [bool(b.get("tools")) for b in requests] == [
                True, True, False, True, True, False] and turn not in json.dumps(requests[2])
            totals = self.http_json(port, token, "GET", path + "/context")[1]["usage_details"]
            checks["metered"] = totals["suggestions"]["calls"] == 2 and totals["inference"]["calls"] == 4
        self.stop_web(web)
        self.record("optional_requests", "Opt in, match the turn and never bill a refresh twice",
                    checks, {"requests": len(self.provider.snapshot())}, time.monotonic() - started)

    def task_context_integrity(self):
        started = time.monotonic()
        home = self.new_home("context-integrity")
        cwd = self.new_project("context-integrity")
        self.provider.reset(lambda body: (
            {"text": "Goal: preserve edits\nConstraints & Preferences: keep pairs\nProgress: two calls executed\nKey Decisions: edit the second call\nNext Steps: compact context\nCritical Context: paired records"} if not body.get("tools") else
            {"text": "Done"} if tool_outputs(body) else {"calls": ["printf first", "printf second"]}))
        run = self.run_cli(home, cwd, ["-p", "Start", "--json"])
        sid = self.result_event(run["stdout"])["sessionId"]
        path = "/api/sessions/" + sid
        web, port, token = self.start_web(home, cwd)

        def context(payload=None):
            return self.http_json(port, token, "POST" if payload else "GET",
                                  path + ("/context" if payload else "/context?raw=1"), payload)

        initial = context()[1]["raw_state"]
        invalid = json.loads(json.dumps(initial))
        invalid["history"][0]["observations"].reverse()
        checks = {"bad_pair": context({"action": "replace_state", "state": invalid})[0] == 400,
                  "bad_index": context({"action": "drop", "indices": [0, 999]})[0] == 400,
                  "unchanged": context()[1]["raw_state"] == initial}
        checks["edit"] = context({"action": "edit", "kind": "call", "index": 0, "call_index": 1,
                                  "text": "printf corrected"})[0] == 200
        edited = context()[1]["raw_state"]["history"][0]
        calls = edited["reply"]["calls"]
        native = [x for x in edited["reply"]["state"] if x.get("type") == "function_call"]
        checks["paired"] = [c["id"] for c in calls] == [o["id"] for o in edited["observations"]]
        checks["native"] = json.loads(native[1]["arguments"]) == calls[1]["arguments"] \
            and calls[1]["arguments"]["command"] == "printf corrected"
        # The recent exchange fits as a whole. Its result must not be clipped
        # to the shorter preview used when sending older groups to the summarizer.
        recent = "exit 7\n" + "甲" * 3100 + "KEEP_LAST_ERROR"
        checks["edit_result"] = context({"action": "edit", "kind": "result", "index": 0,
                                         "obs_index": 1, "text": recent})[0] == 200
        checks["local_shell"] = self.http_json(port, token, "POST", path + "/shell",
                                               {"command": "printf PRIVATE_ONLY", "share": False})[0] == 200
        checks["compact"] = context({"action": "compact"})[0] == 200
        summary_request = request_text(self.provider.snapshot()[-1])
        prompt = context()[1]["raw_prompt"]
        checks["recent_verbatim"] = recent in prompt and recent not in summary_request
        checks["no_resurrection"] = "printf corrected" in prompt and all(
            excluded not in summary_request + prompt for excluded in ["PRIVATE_ONLY", "printf second"])
        checks["one_summary"] = [bool(b.get("tools")) for b in self.provider.snapshot()] == [True, True, False]
        self.stop_web(web)
        self.record("context_integrity", "Preserve pairings and summarize only current model-visible context",
                    checks, {}, time.monotonic() - started)

    def task_compaction_middle(self):
        started = time.monotonic()
        home = self.new_home("compaction-middle")
        cwd = self.new_project("compaction-middle")
        summary = ("Goal: keep the original request and middle decision\n"
                   "Constraints & Preferences: preserve evidence\n"
                   "Progress: older exchanges summarized\n"
                   "Key Decisions: keep MIDDLE_DECISION_MARKER\n"
                   "Next Steps: continue from summary\n"
                   "Critical Context: archive retains full history")
        self.provider.reset(lambda body: {"text": summary} if not body.get("tools") else {"text": "Done"})
        first = self.run_cli(home, cwd, ["-p", "Start", "--json"])
        sid = (self.result_event(first["stdout"]) or {}).get("sessionId", "")
        groups = []
        for index in range(40):
            output = f"row-{index} " + "x" * 4000
            if index == 0:
                output += " OLDEST_GROUP_MARKER"
            if index == 25:
                output += " MIDDLE_DECISION_MARKER"
            groups.append({
                "reply": {
                    "text": "",
                    "calls": [{"id": f"c{index}", "name": "bash", "arguments": {"command": f"cat f{index}"}}],
                    "state": None,
                    "usage": {},
                },
                "observations": [{"id": f"c{index}", "output": output}],
            })
        web, port, token = self.start_web(home, cwd)
        try:
            path = "/api/sessions/" + sid
            state = {"history": groups, "phase": "Ready", "usage": []}
            replaced = self.http_json(port, token, "POST", path + "/context", {
                "action": "replace_state",
                "state": state,
                "prompt": "Initial goal: keep MIDDLE_DECISION_MARKER and original constraints",
            })
            compacted = self.http_json(port, token, "POST", path + "/context", {"action": "compact"})
            raw = self.http_json(port, token, "GET", path + "/context?raw=1")
        finally:
            self.stop_web(web)
        summary_requests = [request_text(body) for body in self.provider.snapshot() if not body.get("tools")]
        summary_input = summary_requests[-1] if summary_requests else ""
        prompt = raw[1].get("raw_prompt", "") if raw[0] == 200 else ""
        archive = compacted[1].get("archive") if compacted[0] == 200 else None
        archive_text = Path(archive).read_text() if isinstance(archive, str) and Path(archive).is_file() else ""
        checks = {
            "replace_ok": replaced[0] == 200,
            "compact_ok": compacted[0] == 200 and bool(summary),
            "summary_seen": len(summary_requests) == 1,
            "middle_in_summary_input": "MIDDLE_DECISION_MARKER" in summary_input,
            "oldest_omitted_from_summary_input": "OLDEST_GROUP_MARKER" not in summary_input
            and "earliest exchanges omitted" in summary_input,
            "original_request_kept": "Initial goal: keep MIDDLE_DECISION_MARKER and original constraints" in prompt
            and "<original_user_request>" in prompt,
            "archive_keeps_full_history": "OLDEST_GROUP_MARKER" in archive_text
            and "MIDDLE_DECISION_MARKER" in archive_text and "row-39 " in archive_text,
            "archive_pointer_in_prompt": isinstance(archive, str) and archive in prompt,
        }
        self.record("compaction_middle", "Overflow compaction drops oldest exchanges and preserves the near-tail middle plus archive",
                    checks, {"summary_input_chars": len(summary_input), "archive": archive},
                    time.monotonic() - started)

    def task_window(self, mode: str):
        started = time.monotonic()
        home = self.new_home("window-" + mode)
        cwd = self.new_project("window-" + mode)
        marker = "MIDDLE_EVIDENCE_7C11"
        (cwd / "evidence.txt").write_text(
            "head\n" + "abcdefghij\n" * 640 + marker + "\n" + "klmnopqrst\n" * 640 + "tail\n"
        )
        if mode == "pressure":
            path = home / "general/config.json"
            path.write_text(json.dumps({**json.loads(path.read_text()), "context_window": 4096}))

        def answer(body):
            i = len(self.provider.requests)
            if i == 2:
                return {"calls": ["printf x >> runs; cat evidence.txt"]}
            if i == 9 and mode == "overflow":
                return {"overflow": True}
            receipts = tool_outputs(body)
            if len(receipts) == 8 and mode != "room":
                # Read the hidden middle through the same tool. Never repeat the write.
                ref = next((line.removeprefix("full log: ") for line in receipts[1].splitlines()
                            if line.startswith("full log: ")), "")
                name = shlex.quote(Path(ref).name)
                return {"calls": [f"""sed -n '642p' "$JEEVES_OUTPUTS"/{name}"""]}
            return {"calls": ["printf x"]} if len(receipts) < 9 else {"text": "END"}

        self.provider.reset(answer)
        run = self.run_cli(home, cwd, ["-p", "Trace evidence", "--json"])
        result = self.result_event(run["stdout"]) or {}
        requests = self.provider.snapshot()
        groups = [tool_outputs(body) for body in requests]
        middle = [marker in out[1] if len(out) >= 2 else None for out in groups]
        ninth = groups[8][1] if len(groups) >= 9 and len(groups[8]) >= 2 else ""
        session = home / "general/sessions" / result.get("sessionId", "") / "session.json"
        checks = {
            "completed": run["exit"] == 0 and result.get("answer") == "END",
            "one_tool": all([t.get("name") for t in b["tools"]] == ["bash"] for b in requests),
            "no_reexecution": (cwd / "runs").is_file() and (cwd / "runs").read_text() == "x",
            "receipt_counts": [len(out) for out in groups] ==
                list(range(9)) + ([8] if mode == "overflow" else []) + [9],
            "full_initial": middle[2:3] == [True],
            "ninth_request": (marker in ninth) == (mode != "pressure") and "full log: " in ninth,
            "final_visibility": bool(middle) and middle[-1] == (mode == "room"),
            "can_recover_middle": mode == "room" or bool(groups and groups[-1] and marker in groups[-1][-1]),
            "stable_prefix": mode != "room" or all(b[:len(a)] == a for a, b in zip(groups, groups[1:])),
            "original_state_retained": session.is_file() and marker in session.read_text(),
        }
        self.record("window_" + mode, "Inspect actual request history under " + mode, checks, {
            "middle_visible": middle, "request_9_chars": len(ninth),
            "requests": len(requests), "tool_results": len(groups[-1]) if groups else 0,
        }, time.monotonic() - started)

    def task_output_view(self):
        start = time.monotonic()
        home, cwd = self.new_home("output-view"), self.new_project("output-view")
        path = "lib/a/long/module/with/several/components.py"
        lines = [f"{path}:{n}:    item_{n} = '例子'\n" for n in range(1, 601)]
        (cwd / "hits").write_text("".join(lines))
        (cwd / "flood").write_text("header\n" + "x" * 50000 + "\nfooter\n")
        (cwd / "source").write_text("line\n" * 2000 + "center\n" + "line\n" * 2000)
        def answer(body):
            receipts = tool_outputs(body)
            if not receipts:
                # stdout and stderr pipes can drain in either order.
                return {"calls": ["cat hits", "cat source", "cat flood",
                                  "cat flood; echo QUIET_FAILURE >&2; cat flood"]}
            if len(receipts) == 4:
                name = Path(receipts[0].splitlines()[1].removeprefix("full log: ")).name
                return {"calls": [f"""sed -n '300p' "$JEEVES_OUTPUTS"/{shlex.quote(name)}""",
                                  "head -n 20 hits", "printf stable", "echo -n stable",
                                  "printf stable; exit 1",
                                  "cat flood; echo 'AssertionError: gap'; cat flood; exit 1"]}
            return {"text": "Done"}

        self.provider.reset(answer)
        run = self.run_cli(home, cwd, ["-p", "Inspect output", "--json"])
        requests = self.provider.snapshot()
        outputs = tool_outputs(requests[-1])
        first, source, flood, mixed, recovered, small = (outputs + [""] * 6)[:6]
        original = "".join(lines[:20])
        self.record("output_view", "Keep raw logs, bounded previews and stderr diagnostics with a stable request prefix", {
            "paired": run["exit"] == 0 and len(requests) == 3 and len(outputs) == 10,
            "verbatim_repeats": outputs[6:9] == ["exit 0\nstable", "exit 0\nstable", "exit 1\nstable"],
            "verbatim_source": source.endswith((cwd / "source").read_text()),
            "diagnostic": mixed.startswith("exit 0\n") and "QUIET_FAILURE" in mixed,
            "bounded_flood": len(flood) < 25000 and "header" in flood and "footer" in flood and "full log: " in flood,
            "raw_log": recovered == "exit 0\n" + lines[299],
            "cache_prefix": len(requests) == 3 and outputs[:4] == tool_outputs(requests[1]),
        }, {"hits_bytes": len(first.encode()), "flood_bytes": len(flood.encode()),
            "inline_before": len(original.encode()), "inline_after": len(small.encode())},
            time.monotonic() - start)

    def task_shell_facts(self):
        start = time.monotonic()
        home, cwd = self.new_home("shell-facts"), self.new_project("shell-facts")
        def answer(body):
            if not tool_outputs(body):
                return {"calls": ["sleep 1; printf checked >> result; cat result"]}
            return {"text": "Done"}

        self.provider.reset(answer)
        run = self.run_cli(home, cwd, ["-p", "Run the check", "--json"])
        plain = self.provider.snapshot()
        outputs = tool_outputs(plain[-1]) if plain else []
        no_init = not (cwd / ".git").exists()
        subprocess.run(["git", "init", "-q"], cwd=cwd, env=self.env(home), check=True)
        nested = cwd / "sub"
        nested.mkdir()
        (home / "general/hooks.json").write_text(json.dumps({"pre_bash": "cat >/dev/null; sleep 1"}))
        self.provider.reset(lambda b: {"text": "Done"} if tool_outputs(b) else {"calls": ["printf quick"]})
        repo = self.run_cli(home, nested, ["-p", "Inspect", "--json"])
        nested_requests = self.provider.snapshot()
        # A broken Git file is a discovery error, not evidence of absence.
        broken = self.new_project("shell-invalid-git")
        (broken / ".git").write_text("invalid gitfile")
        self.provider.reset(lambda b: {"text": "Done"})
        unknown = self.run_cli(home, broken, ["-p", "Inspect", "--json"])
        broken_requests = self.provider.snapshot()
        self.record("shell_facts", "Use existing workspace discovery and observe slow commands", {
            "completed": run["exit"] == repo["exit"] == unknown["exit"] == 0,
            "no_hidden_call": len(plain) == len(nested_requests) == 2 and len(broken_requests) == 1,
            "excludes_hook": bool(nested_requests) and tool_outputs(nested_requests[-1]) == ["exit 0\nquick"],
            "unknown": bool(broken_requests)
            and "no Git repository" not in broken_requests[0]["tools"][0]["description"],
            "stable_tool": len(plain) == 2 and plain[0]["tools"] == plain[1]["tools"]
            and [t["name"] for t in plain[0]["tools"]] == ["bash"],
            "plain": bool(plain) and "no Git repository" in plain[0]["tools"][0]["description"],
            "nested": bool(nested_requests)
            and "no Git repository" not in nested_requests[0]["tools"][0]["description"],
            "no_workspace_mutation": no_init and (cwd / "result").read_text() == "checked",
            "duration": len(outputs) == 1 and outputs[0].startswith("exit 0\nchecked\n[elapsed ")
            and outputs[0].endswith("s]"),
        }, {}, time.monotonic() - start)

    def task_call_groups(self):
        start = time.monotonic()
        home, cwd = self.new_home("groups"), self.new_project("groups")

        def answer(body):
            receipts = tool_outputs(body)
            if not receipts:
                return {"calls": ["printf bad >> order", "", "touch skipped"]}
            if len(receipts) == 3:
                return {"calls": ["printf a >> order", "exit 7", "cat order; printf b >> order"]}
            return {"text": "Done"}

        self.provider.reset(answer)
        run = self.run_cli(home, cwd, ["-p", "Check order", "--json"])
        result = self.result_event(run["stdout"]) or {}
        requests = self.provider.snapshot()
        items = requests[-1]["input"] if requests else []
        calls = [i["call_id"] for i in items if i.get("type") == "function_call"]
        outputs = [i for i in items if i.get("type") == "function_call_output"]
        receipts = tool_outputs(requests[-1]) if requests else []
        evidence = result.get("evidence", {})
        self.record("call_groups", "Reject before execution and let the model submit a corrected group", {
            "done": run["exit"] == 0 and result.get("answer") == "Done" and len(requests) == 3,
            "native": all(b.get("parallel_tool_calls") and [t["name"] for t in b["tools"]] == ["bash"]
                          for b in requests),
            "paired": len(calls) == 6 and calls == [item["call_id"] for item in outputs],
            "preflight": len(receipts) == 6 and "expected" in receipts[1]
            and all("not executed" in s.lower() for s in receipts[:3]),
            "no_partial_write": not (cwd / "skipped").exists() and (cwd / "order").is_file()
            and (cwd / "order").read_text() == "ab",
            "run_in_order": receipts[3:] == ["exit 0\n", "exit 7\n", "exit 0\na"],
            "actual_execution_only": evidence.get("commands") == 3 and evidence.get("failed") == 1,
        }, {}, time.monotonic() - start)

    def task_deliveries(self):
        # Each expected file comes from the fixture, independently of the final response.
        cases = [
            ("code", "calc.py", "def add(x, y): return x-y\n",
             "sed 's/x-y/x+y/' calc.py > next && mv next calc.py",
             "calc.py", "def add(x, y): return x+y\n", "python3 -B -c 'from calc import add; assert add(3, 5) == 8'"),
            ("data", "ledger.csv", "item,cost\na,2\nb,5\n",
             """awk -F, 'NR>1 {n+=$2} END {print "total"; print n}' ledger.csv > totals.csv""",
             "totals.csv", "total\n7\n", 'test "$(tail -1 totals.csv)" = 7'),
            ("research", "source.txt", "2024: 18\n2025: 31\n",
             """awk '/2025/ {print $0 " [source.txt:2]"}' source.txt > finding.md""",
             "finding.md", "2025: 31 [source.txt:2]\n", 'grep -Fq "$(sed -n 2p source.txt) [source.txt:2]" finding.md'),
            ("document", "draft.md", "# Draft\n\nKeep me.\n",
             "sed 's/# Draft/# Final/' draft.md > final.md",
             "final.md", "# Final\n\nKeep me.\n", "grep -qx '# Final' final.md && grep -qx 'Keep me.' final.md"),
            ("files", "notes.txt", "line 1\n",
             "mkdir archive && mv notes.txt archive/notes.txt",
             "archive/notes.txt", "line 1\n", "test ! -f notes.txt && test -s archive/notes.txt"),
        ]
        home = self.new_home("deliveries")
        for kind, source, initial, command, target, expected, check in cases:
            start = time.monotonic()
            cwd = self.new_project("deliver-" + kind)
            (cwd / source).write_text(initial)
            self.provider.reset(lambda b: {"text": "Done"} if tool_outputs(b) else {"calls": [command]})
            run = self.run_cli(home, cwd, ["-p", "Deliver " + kind, "--json"])
            result = self.result_event(run["stdout"]) or {}
            evidence = result.get("evidence", {})
            sid = result.get("sessionId", "")
            def read(*args):
                response = self.run_cli(home, cwd, list(args))
                return json.loads(response["stdout"]) if response["exit"] == 0 else {}

            before = read("evidence", sid)
            files = {target, source} if kind == "files" else {target}
            current = {str(f.relative_to(cwd)): f.read_text() for f in cwd.rglob("*") if f.is_file()}
            wanted = {source: initial} if kind != "files" else {}
            wanted[target] = expected
            checked = read("verify", sid, check)
            after = read("evidence", sid)
            (cwd / target).write_text("changed later\n")
            stale = read("evidence", sid)
            self.record("deliver_" + kind, "Check " + kind + " output after restart", {
                "responded": run["exit"] == 0 and result.get("status") == "completed",
                "exact_workspace": current == wanted,
                "snapshot_paths": {f["path"] for f in before.get("files", [])} == files,
                "no_implicit_pass": evidence.get("verification") == "not_run" and evidence == before.get("evidence"),
                "explicit_check": checked.get("verification") == "passed" and not checked.get("shared"),
                "retained_check": after.get("evidence", {}).get("verification") == "passed",
                "stale_after_change": stale.get("evidence", {}).get("verification") == "stale",
                "no_extra_model_calls": len(self.provider.snapshot()) == 2,
            }, {"artifact": target}, time.monotonic() - start)

    def task_missing_reply(self):
        # A rejected next request must not hide a valid patch or count as a delivered answer.
        start = time.monotonic()
        home, cwd = self.new_home("rejected"), self.new_project("rejected")
        self.provider.reset(lambda b: {"reject": True} if tool_outputs(b)
                            else {"calls": ["printf x >> result.txt"]})
        attempt = self.run_cli(home, cwd, ["-p", "Append once", "--json"])
        result = self.result_event(attempt["stdout"]) or {}
        sid = result.get("sessionId", "")

        def receipt():
            read = self.run_cli(home, cwd, ["evidence", sid])
            return (json.loads(read["stdout"]).get("evidence") or {}) if read["exit"] == 0 else {}

        before = receipt()
        check = self.run_cli(home, cwd, ["verify", sid, 'test "$(cat result.txt)" = x'])
        after = receipt()
        empty = self.run_cli(home, cwd, ["--resume", sid, "-p", " ", "--json"])
        early = self.result_event(empty["stdout"]) or {}
        (cwd / "new-change").write_text("unverified")
        stale = self.run_cli(home, cwd, ["verify", sid, "touch should-not-run"])
        self.record("missing_reply", "Verify an edit after the next request is rejected", {
            "no_delivery": attempt["exit"] != 0 and result.get("status") == "error",
            "recorded": before.get("commands") == 1 and before.get("files_changed") == 1,
            "in_result": result.get("evidence") == before and not result.get("answer"),
            "metered": result.get("modelCalls") == 2 and result.get("inputTokens", 0) > 0
            and result.get("outputTokens", 0) > 0,
            "no_implicit_pass": before.get("verification") == "not_run",
            "verified_file": check["exit"] == 0 and after.get("verification") == "passed",
            "no_previous_receipt": empty["exit"] != 0 and early.get("status") == "error"
            and "evidence" not in early and "modelCalls" not in early,
            "stale_denied": stale["exit"] != 0 and not (cwd / "should-not-run").exists(),
            "still_no_answer": before.get("response") == after.get("response") == "error",
            "no_replay": len(self.provider.snapshot()) == 2 and (cwd / "result.txt").is_file()
            and (cwd / "result.txt").read_text() == "x",
        }, {}, time.monotonic() - start)

    def run(self, suite: str = "all", live_home: Path | None = None):
        if live_home is not None:
            self.task_live(live_home)
            return
        if suite in ("all", "harness"):
            for mode in ("room", "pressure", "overflow"):
                self.task_window(mode)
            self.task_window_settings()
            self.task_summary_requests()
            self.task_compaction_middle()
            self.task_interrupted_evidence()
            self.task_optional_requests()
            self.task_context_integrity()
            self.task_output_view()
            self.task_shell_facts()
            self.task_call_groups()
            self.task_deliveries()
            self.task_missing_reply()
        if suite in ("all", "skills"):
            self.task_skills_injection_scope()
            self.task_skills_read_full_file()
        if suite in ("all", "mcp"):
            self.task_mcp_discovery_call_error()
        if suite in ("all", "memory"):
            self.task_memory_session_recall_isolation()
            self.task_memory_compaction_summary()
            self.task_memory_context_edit()
            self.task_personal_preference_forget()


def write_outputs(out: Path, harness: Harness, mode: str, binary: Path):
    applicable = [t for t in harness.tasks if t["status"] in ("pass", "fail")]
    summary = {
        "suite": "capabilities-v1",
        "mode": mode,
        "binary": str(binary),
        "generated_at": now_iso(),
        "aggregate": {
            "tasks": len(harness.tasks),
            "applicable": len(applicable),
            "passed": sum(1 for t in applicable if t["status"] == "pass"),
            "failed": sum(1 for t in applicable if t["status"] == "fail"),
            "n_a": sum(1 for t in harness.tasks if t["status"] == "n/a"),
        },
        "tasks": harness.tasks,
        "notes": [
            "Offline mode uses a local scripted Responses API server; skill checks validate discovery, scope and on-demand loading. They do not assess real model judgment.",
            "Live mode is non-deterministic and uses a copied config/auth from --live-home; it is not part of the default deterministic gate.",
        ],
    }
    (out / "summary.json").write_text(json.dumps(summary, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    with (out / "results.csv").open("w", encoding="utf-8", newline="") as fh:
        writer = csv.writer(fh)
        writer.writerow(["task", "title", "status", "checks_passed", "checks_total", "failed_checks", "duration_s"])
        for task in harness.tasks:
            checks = task.get("checks") or {}
            writer.writerow([
                task["id"],
                task["title"],
                task["status"],
                sum(1 for value in checks.values() if value),
                len(checks),
                ";".join(task.get("failed_checks") or []),
                task.get("duration_s", 0),
            ])
    return summary


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--bin", type=Path, default=DEFAULT_BIN, help=f"jeeves binary (default: {DEFAULT_BIN})")
    ap.add_argument("--suite", choices=["all", "skills", "mcp", "memory", "harness"], default="all")
    ap.add_argument("--out", type=Path, default=Path(__file__).resolve().parent / ".runs" / "latest", help="output directory")
    ap.add_argument("--keep", action="store_true", help="keep temporary homes/projects under the OS temp directory")
    ap.add_argument("--live-home", type=Path, default=None, help="run live model tasks using a prepared JEEVES_HOME (copies config.json/auth.json into temp homes)")
    args = ap.parse_args()
    binary = args.bin.resolve()
    if not binary.is_file():
        sys.exit(f"jeeves binary not found at {binary}; build with `cargo build -p jeeves-cli --bin jeeves` or pass --bin")
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    if args.live_home is not None:
        live_home = args.live_home.resolve()
        if not (live_home / "general" / "config.json").is_file():
            sys.exit(f"{live_home}/general/config.json is missing; run `jeeves login ...` there first")
    else:
        live_home = None
    harness = Harness(binary, out, keep=args.keep)
    try:
        harness.run(args.suite, live_home=live_home)
        summary = write_outputs(out, harness, "live" if live_home else "offline", binary)
    finally:
        harness.close()
    for task in summary["tasks"]:
        print(f"{task['status']:4} {task['id']}: {task['title']}")
        if task.get("failed_checks"):
            print("     failed:", ", ".join(task["failed_checks"]))
    agg = summary["aggregate"]
    print(f"\n{agg['passed']}/{agg['applicable']} applicable tasks passed; {agg['n_a']} n/a; report: {out / 'summary.json'}")
    return 0 if agg.get("failed", 0) == 0 else 1


if __name__ == "__main__":
    sys.exit(main())
