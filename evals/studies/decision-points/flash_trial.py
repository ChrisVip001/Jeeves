"""Meter a single public General trial. Credentials and isolated workspaces stay with the caller."""

import hashlib
import json
import time

from transport import FlashTransport, remaining

MODEL = "deepseek-flash"
REQUESTS, SECONDS = 24, 240
INPUT, OUTPUT = 192_000, 12_283


def encode(value):
    return json.dumps(value, ensure_ascii=False, sort_keys=True, allow_nan=False, separators=(",", ":")).encode()


class FlashTrial:
    """Retain the frozen evaluation envelope and stop on any ambiguous submission."""

    def __init__(self, started):
        self.deadline = started + SECONDS
        self.transport = FlashTransport()
        self.inputs = self.outputs = self.attempts = 0
        self._prefix = None
        self.stopped = False

    def close(self):
        self.stopped = True
        self.transport.close()

    def _reserve(self, messages, tools, wire):
        """Use measured tokens for an unchanged prompt. Bound only unseen text.

        The provider can add framing, so retain the 1024 token margin and
        conservatively allow one token per encoded byte for unmetered data.
        Never infer reuse from length or cache hits. No message text is saved.
        """
        if self._prefix:
            count, digest, tokens = self._prefix
            prefix = encode([tools, messages[:count]])
            if hashlib.sha256(prefix).digest() == digest:
                return tokens + len(encode(messages[count:])) + 1024
        return len(wire) + 1024

    def complete(self, body, secret, local_token, event):
        if self.stopped:
            raise RuntimeError("trial closed")
        self.stopped = True
        self.attempts += 1
        event.update(stage="local", sent=False)
        try:
            remaining(self.deadline)
            limit = OUTPUT - self.outputs
            if self.attempts > REQUESTS or limit < 64 or self.inputs >= INPUT:
                raise ValueError("limit")
            if (
                body["model"] != MODEL
                or body["thinking"]["type"] != "enabled"
                or body["reasoning_effort"] != "medium"
                or [tool["function"]["name"] for tool in body["tools"]] != ["bash"]
            ):
                raise ValueError("unexpected configuration")
            wire = encode({
                "model": MODEL,
                "messages": body["messages"],
                "tools": body["tools"],
                "thinking": {"type": "enabled"},
                "reasoning_effort": "medium",
                "max_tokens": limit,
            })
            reserve = self._reserve(body["messages"], body["tools"], wire)
            event.update(wire=len(wire), reserved_input=reserve)
            if reserve > INPUT - self.inputs:
                raise ValueError("input_reserve")
            if any(item in wire for item in (secret, local_token, b"/Users/", b".benchmark-private")):
                raise ValueError("private content")
            start = time.monotonic()
            try:
                response = self.transport.post(wire, secret, self.deadline, event)
            finally:
                event["ms"] = round(1000 * (time.monotonic() - start))
            reply = json.loads(response)
            u = reply["usage"]
            i, o, cached = u["prompt_tokens"], u["completion_tokens"], u["prompt_cache_hit_tokens"]
            if (
                reply["model"] != MODEL
                or any(type(value) is not int for value in (i, o, cached))
                or not 0 <= cached <= i <= INPUT - self.inputs
                or not 0 <= o <= limit
            ):
                raise ValueError("invalid usage")
            self.inputs += i
            self.outputs += o
            messages = body["messages"]
            self._prefix = len(messages), hashlib.sha256(encode([body["tools"], messages])).digest(), i
            event.update(input=i, output=o, cached=cached)
            remaining(self.deadline)
            self.stopped = False
            return reply
        finally:
            if self.stopped:
                self.transport.close()
