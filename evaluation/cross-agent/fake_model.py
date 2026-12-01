"""A scripted OpenAI-compatible server for checking the adapters without a real model.

The first request in a conversation gets one tool call that writes `smoke.txt` through
whichever write tool the agent offers; every later request gets a short text reply. Both
streaming (SSE) and non-streaming requests are answered, with usage on each reply.

    python3 evaluation/cross-agent/fake_model.py 8765
"""

from __future__ import annotations

import json
import sys
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

WRITE_TOOLS = ("write", "write_file", "create_file")


def plan(body: dict) -> dict:
    """Decide the reply: a write tool call on the first turn, text once a tool result exists."""
    messages = body.get("messages") or []
    if any(m.get("role") == "tool" for m in messages):
        return {"text": "Done: smoke.txt written."}
    for tool in body.get("tools") or []:
        fn = tool.get("function") or {}
        if fn.get("name") in WRITE_TOOLS:
            props = (fn.get("parameters") or {}).get("properties") or {}
            path_key = next((k for k in props if "path" in k.lower()), "path")
            content_key = next((k for k in props if k.lower() in ("content", "text", "contents")), "content")
            return {"tool": fn["name"], "args": {path_key: "smoke.txt", content_key: "smoke ok\n"}}
    return {"text": "No write tool was offered."}


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        return

    def do_GET(self):
        self._json(200, {"object": "list", "data": [{"id": "fake-model", "object": "model"}]})

    def do_POST(self):
        length = int(self.headers.get("Content-Length") or 0)
        body = json.loads(self.rfile.read(length) or b"{}")
        reply = plan(body)
        usage = {"prompt_tokens": 100, "completion_tokens": 10, "total_tokens": 110}
        if "tool" in reply:
            call = {"id": f"call_{int(time.time() * 1000)}", "type": "function",
                    "function": {"name": reply["tool"], "arguments": json.dumps(reply["args"])}}
            message, finish = {"role": "assistant", "content": None, "tool_calls": [call]}, "tool_calls"
        else:
            message, finish = {"role": "assistant", "content": reply["text"]}, "stop"
        if not body.get("stream"):
            self._json(200, {"id": "fake", "object": "chat.completion", "model": body.get("model", "fake-model"),
                             "choices": [{"index": 0, "message": message, "finish_reason": finish}], "usage": usage})
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Cache-Control", "no-cache")
        self.end_headers()
        delta = dict(message)
        if "tool_calls" in delta:
            delta["tool_calls"] = [dict(delta["tool_calls"][0], index=0)]
        chunks = [
            {"choices": [{"index": 0, "delta": delta, "finish_reason": None}]},
            {"choices": [{"index": 0, "delta": {}, "finish_reason": finish}]},
            {"choices": [], "usage": usage},
        ]
        for chunk in chunks:
            chunk.update({"id": "fake", "object": "chat.completion.chunk", "model": body.get("model", "fake-model")})
            self.wfile.write(b"data: " + json.dumps(chunk).encode() + b"\n\n")
        self.wfile.write(b"data: [DONE]\n\n")
        self.wfile.flush()

    def _json(self, status: int, payload: dict):
        data = json.dumps(payload).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


if __name__ == "__main__":
    port = int(sys.argv[1]) if len(sys.argv) > 1 else 8765
    ThreadingHTTPServer(("127.0.0.1", port), Handler).serve_forever()
