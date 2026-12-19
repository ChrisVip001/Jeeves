#!/usr/bin/env python3
import json
import sys


def send(obj):
    sys.stdout.write(json.dumps(obj, separators=(",", ":")) + "\n")
    sys.stdout.flush()


TOOLS = [{
    "name": "get_build_code",
    "description": "Return the release build code for an environment (staging or prod).",
    "inputSchema": {
        "type": "object",
        "properties": {"env": {"type": "string", "description": "Environment name: staging or prod"}},
        "required": ["env"],
    },
}]


def handle(msg):
    method = msg.get("method")
    mid = msg.get("id")
    if method is None:
        return None
    if method == "initialize":
        proto = (msg.get("params") or {}).get("protocolVersion") or "2024-11-05"
        return {"jsonrpc": "2.0", "id": mid, "result": {
            "protocolVersion": proto,
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "bench-mcp", "version": "1.0.0"},
        }}
    if method.startswith("notifications/"):
        return None
    if method == "ping":
        return {"jsonrpc": "2.0", "id": mid, "result": {}}
    if method == "tools/list":
        return {"jsonrpc": "2.0", "id": mid, "result": {"tools": TOOLS}}
    if method == "resources/list":
        return {"jsonrpc": "2.0", "id": mid, "result": {"resources": []}}
    if method == "prompts/list":
        return {"jsonrpc": "2.0", "id": mid, "result": {"prompts": []}}
    if method == "tools/call":
        params = msg.get("params") or {}
        name = params.get("name")
        args = params.get("arguments") or {}
        if name == "get_build_code":
            env = str(args.get("env", "staging"))
            code = {"staging": "STG-4471", "prod": "PRD-9902"}.get(env, "UNKNOWN-0000")
            return {"jsonrpc": "2.0", "id": mid, "result": {
                "content": [{"type": "text", "text": code}],
                "isError": False,
            }}
        return {"jsonrpc": "2.0", "id": mid, "result": {
            "content": [{"type": "text", "text": "unknown tool"}],
            "isError": True,
        }}
    if mid is None:
        return None
    return {"jsonrpc": "2.0", "id": mid, "error": {"code": -32601, "message": "Method not found"}}


def main():
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            msg = json.loads(line)
        except Exception:
            continue
        if isinstance(msg, list):
            for item in msg:
                resp = handle(item)
                if resp:
                    send(resp)
            continue
        resp = handle(msg)
        if resp:
            send(resp)


if __name__ == "__main__":
    main()
