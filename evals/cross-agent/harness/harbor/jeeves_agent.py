from __future__ import annotations

import json
import os
import shlex
from pathlib import Path

from harbor.agents.base import BaseAgent
from harbor.environments.base import BaseEnvironment
from harbor.models.agent.context import AgentContext

BIN = Path(os.environ.get("JEEVES_LINUX_BIN", "/tmp/jeeves-linux-amd64-build/agent-general"))
ROOT = "/tmp/jeeves-run"


class JeevesAgent(BaseAgent):
    @staticmethod
    def name() -> str:
        return "jeeves"

    def version(self) -> str | None:
        return "0.1.0"

    async def setup(self, environment: BaseEnvironment) -> None:
        r = await environment.exec(
            f"mkdir -p {ROOT}/bin {ROOT}/home {ROOT}/state && chmod 755 {ROOT} {ROOT}/bin"
        )
        if r.return_code != 0:
            raise RuntimeError(f"jeeves setup mkdir failed: {r.stderr or r.stdout}")
        await environment.upload_file(BIN, f"{ROOT}/bin/agent-general")
        # Some tasks run as a non-root container user; uploads are root-owned, so
        # rely on the uploaded mode (0755) and only best-effort chmod.
        r = await environment.exec(f"chmod +x {ROOT}/bin/agent-general 2>/dev/null || true")
        if r.return_code != 0:
            raise RuntimeError(f"jeeves setup chmod failed: {r.stderr or r.stdout}")
        r = await environment.exec(f"test -x {ROOT}/bin/agent-general")
        if r.return_code != 0:
            raise RuntimeError(f"jeeves setup executable check failed: {r.stderr or r.stdout}")

    async def run(self, instruction: str, environment: BaseEnvironment, context: AgentContext) -> None:
        model = (self.model_name or "openai/gpt-6.2-sol").strip()
        model_id = model.split("/", 1)[-1]
        provider = (
            "deepseek"
            if model.lower().startswith("deepseek/") or "deepseek" in model_id.lower()
            else "openai-responses"
        )
        cmd = [f"{ROOT}/bin/agent-general", "-p", instruction, "--json", "--provider", provider, "--model", model_id]
        env = dict(self._extra_env)
        key = "DEEPSEEK_API_KEY" if provider == "deepseek" else "OPENAI_API_KEY"
        for name in ("OPENAI_API_KEY", "DEEPSEEK_API_KEY"):
            if name != key:
                env.pop(name, None)
        if value := self._get_env(key):
            env[key] = value
        env["HOME"] = f"{ROOT}/home"
        env["JEEVES_HOME"] = f"{ROOT}/state"
        command = " ".join(shlex.quote(part) for part in cmd)
        wrapped = f"cd /app 2>/dev/null || cd /; {command} > {ROOT}/out.jsonl 2> {ROOT}/err.log"
        r = await environment.exec(wrapped, env=env)
        if r.return_code != 0:
            diag = await environment.exec(
                f"tail -n 20 {ROOT}/out.jsonl; echo ---ERR---; tail -n 30 {ROOT}/err.log",
                env=env,
            )
            raise RuntimeError(
                f"jeeves exited {r.return_code}: {(diag.stdout or '')[-2000:]}"
            )
        info = await environment.exec(
            f"grep '\"type\":\"result\"' {ROOT}/out.jsonl | tail -n 1; echo ---ERR---; tail -n 10 {ROOT}/err.log"
        )
        text = info.stdout or ""
        result_part, _, err_tail = text.partition("\n---ERR---\n")
        result = None
        for line in result_part.splitlines():
            try:
                obj = json.loads(line)
            except Exception:
                continue
            if obj.get("type") == "result":
                result = obj
        if result:
            context.n_input_tokens = int(result.get("inputTokens") or 0)
            context.n_output_tokens = int(result.get("outputTokens") or 0)
            context.metadata = {
                "harness": "jeeves",
                "version": self.version(),
                "model_calls": result.get("modelCalls"),
                "answer": result.get("answer"),
                "session_id": result.get("sessionId"),
                "status": result.get("status"),
                "stderr_tail": err_tail[-1000:],
            }
        else:
            context.metadata = {
                "harness": "jeeves",
                "version": self.version(),
                "stdout_tail": (r.stdout or "")[-1000:],
                "stderr_tail": ((r.stderr or "") + err_tail)[-1000:],
            }
