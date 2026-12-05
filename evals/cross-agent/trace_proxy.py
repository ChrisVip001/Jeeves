"""A recording pass-through between an agent and the model endpoint.

Every run gets its own proxy on a free local port. The agent talks to the proxy as if it were
the endpoint. The proxy checks a per-run credential, replaces it with the real API key, and
streams the reply back. For each model request it appends the request body and reassembled
reply to `requests.jsonl`. Headers are omitted.
"""

from __future__ import annotations

import json
import secrets
import sys
import threading
import time
import urllib.error
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import urlparse

HOP_HEADERS = {"host", "content-length", "connection", "accept-encoding", "transfer-encoding"}


def _assemble(chunks: list[dict]) -> dict:
    """Fold OpenAI chat-completion stream chunks into one message plus usage."""
    text, reasoning, calls, finish, usage = [], [], {}, None, None
    for chunk in chunks:
        usage = chunk.get("usage") or usage
        for choice in chunk.get("choices") or []:
            delta = choice.get("delta") or {}
            finish = choice.get("finish_reason") or finish
            if delta.get("content"):
                text.append(delta["content"])
            if delta.get("reasoning_content"):
                reasoning.append(delta["reasoning_content"])
            for call in delta.get("tool_calls") or []:
                slot = calls.setdefault(call.get("index", 0), {"name": "", "arguments": ""})
                fn = call.get("function") or {}
                slot["name"] += fn.get("name") or ""
                slot["arguments"] += fn.get("arguments") or ""
    return {
        "content": "".join(text),
        "reasoning_chars": len("".join(reasoning)),
        "tool_calls": [calls[i] for i in sorted(calls)],
        "finish_reason": finish,
        "usage": usage,
    }


def _plain(body: dict) -> dict:
    choice = (body.get("choices") or [{}])[0]
    message = choice.get("message") or {}
    return {
        "content": message.get("content") or "",
        "reasoning_chars": len(message.get("reasoning_content") or ""),
        "tool_calls": [
            {"name": (c.get("function") or {}).get("name", ""), "arguments": (c.get("function") or {}).get("arguments", "")}
            for c in message.get("tool_calls") or []
        ],
        "finish_reason": choice.get("finish_reason"),
        "usage": body.get("usage"),
    }


class _QuietServer(ThreadingHTTPServer):
    """Agents drop idle keep-alive connections; a reset there is normal, not an error to print."""

    daemon_threads = True

    def handle_error(self, request, client_address):
        if isinstance(sys.exc_info()[1], (ConnectionResetError, BrokenPipeError)):
            return
        super().handle_error(request, client_address)


class TraceProxy:
    def __init__(self, upstream: str, trace: Path, api_key: str, *, model_only: bool = False,
                 completion_budget: tuple[str, int, int] | None = None):
        parsed = urlparse(upstream)
        self.origin = f"{parsed.scheme}://{parsed.netloc}"
        self.prefix = parsed.path.rstrip("/")
        self.trace = trace
        self.api_key = api_key
        self.model_only = model_only
        self.client_key = secrets.token_urlsafe(24)
        self.completion_budget = completion_budget
        self.completions = 0
        self.phase = None
        self.sequence = 0
        self.lock = threading.Lock()
        self.server = _QuietServer(("127.0.0.1", 0), self._handler())
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)

    @property
    def base_url(self) -> str:
        return f"http://127.0.0.1:{self.server.server_address[1]}{self.prefix}"

    def __enter__(self) -> "TraceProxy":
        self.thread.start()
        return self

    def __exit__(self, *_):
        self.server.shutdown()
        self.server.server_close()

    def _record(self, row: dict) -> None:
        with self.lock, self.trace.open("a") as out:
            out.write(json.dumps(row, ensure_ascii=False) + "\n")

    def _handler(self):
        proxy = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *_):
                return

            def do_GET(self):
                self._forward(None)

            def do_POST(self):
                length = int(self.headers.get("Content-Length") or 0)
                self._forward(self.rfile.read(length))

            def _forward(self, data: bytes | None):
                if proxy.model_only and (self.command, urlparse(self.path).path) not in {
                    ("GET", proxy.prefix + "/models"),
                    ("POST", proxy.prefix + "/chat/completions"),
                }:
                    self.send_error(403)
                    return
                authorization = self.headers.get("Authorization", "").encode()
                if not secrets.compare_digest(authorization, f"Bearer {proxy.client_key}".encode()):
                    self.send_error(401)
                    return
                phase = proxy.phase
                if proxy.completion_budget and self.command == "POST":
                    model, limit, output_cap = proxy.completion_budget
                    body = json.loads(data)
                    with proxy.lock:
                        if body.get("model") != model or proxy.completions >= limit:
                            self.send_error(400, "Benchmark model or request limit")
                            return
                        proxy.completions += 1
                    body["max_tokens"] = min(body.get("max_tokens") or output_cap, output_cap)
                    data = json.dumps(body).encode()
                headers = {k: v for k, v in self.headers.items() if k.lower() not in HOP_HEADERS | {"authorization"}}
                headers["Authorization"] = f"Bearer {proxy.api_key}"
                request = urllib.request.Request(proxy.origin + self.path, data=data, headers=headers, method=self.command)
                started = time.monotonic()
                with proxy.lock:
                    proxy.sequence += 1
                    sequence = proxy.sequence
                try:
                    upstream = urllib.request.urlopen(request, timeout=600)
                except urllib.error.HTTPError as error:
                    upstream = error
                status = upstream.status if hasattr(upstream, "status") else upstream.code
                kind = upstream.headers.get("Content-Type", "")
                self.send_response(status)
                for key, value in upstream.headers.items():
                    if key.lower() not in HOP_HEADERS:
                        self.send_header(key, value)
                self.send_header("Transfer-Encoding", "chunked")
                self.end_headers()
                raw = bytearray()
                while True:
                    piece = upstream.read1(65536) if hasattr(upstream, "read1") else upstream.read(65536)
                    if not piece:
                        break
                    raw.extend(piece)
                    self.wfile.write(f"{len(piece):x}\r\n".encode() + piece + b"\r\n")
                    self.wfile.flush()
                self.wfile.write(b"0\r\n\r\n")
                self.wfile.flush()
                if data is None or not self.path.endswith("/chat/completions"):
                    return
                try:
                    body = json.loads(data)
                except ValueError:
                    body = {}
                text = raw.decode("utf-8", "replace")
                if "text/event-stream" in kind:
                    chunks = []
                    for line in text.splitlines():
                        if line.startswith("data:") and line[5:].strip() not in ("", "[DONE]"):
                            try:
                                chunks.append(json.loads(line[5:]))
                            except ValueError:
                                pass
                    reply = _assemble(chunks)
                    response_model = next((chunk["model"] for chunk in chunks if chunk.get("model")), None)
                else:
                    response_model = None
                    try:
                        response = json.loads(text)
                        response_model = response.get("model")
                        reply = _plain(response)
                    except ValueError:
                        reply = {"error": text[:2000]}
                proxy._record({
                    "sequence": sequence,
                    "status": status,
                    **({"phase": phase, "response_model": response_model} if proxy.completion_budget else {}),
                    "seconds": round(time.monotonic() - started, 3),
                    "request": body,
                    "reply": reply,
                })

        return Handler
