"""Reconstruct fixed requests offline from local public inputs. Output digests only."""

import argparse
import hashlib
import json
from pathlib import Path
import re

from nodes import ARMS, NODES, condition, fingerprint
from report import HERE, require, rows, study


def history(case, prompt, source, template):
    """Reproduce the scripted receipt bytes. Never interpret or execute shell text."""
    node = NODES[case]
    lines = source.splitlines(keepends=True)
    ranges = re.findall(r"(\d+),(\d+)p", node.commands[0])
    selected = "".join("".join(lines[int(a) - 1 : int(b)]) for a, b in ranges)
    first = "exit 0\nfull log: $JEEVES_OUTPUTS/call_public1.log\n" + selected
    messages = [
        dict(role="system", content=template["system"]),
        dict(role="user", content=prompt.strip()),
    ]
    for i, cmd in enumerate(node.commands, 1):
        ident = f"call_public{i}"
        fn = dict(name="bash", arguments=json.dumps({"command": cmd}, separators=(",", ":")))
        call = dict(id=ident, type="function", function=fn)
        messages.append(dict(role="assistant", content="", reasoning_content="", tool_calls=[call]))
        result = first if i == 1 else "exit 0\n"
        if i == len(node.commands):
            result = template["observations"][case]
        messages.append(dict(role="tool", tool_call_id=ident, content=result))
    return dict(messages=messages, tools=template["tools"])


def request_digest(arm, view):
    """Only the two frozen request envelopes, with no URL, token, or client."""
    if arm != "sol_full":
        return fingerprint(
            dict(
                model="deepseek-flash",
                max_tokens=4096,
                reasoning_effort="medium",
                thinking={"type": "enabled"},
                **view,
            )
        )
    items = []
    for msg in view["messages"]:
        if msg["role"] == "tool":
            items.append(
                dict(type="function_call_output", call_id=msg["tool_call_id"], output=msg["content"])
            )
        elif msg["role"] == "assistant":
            (call,) = msg["tool_calls"]
            items.append(dict(type="function_call", call_id=call["id"], **call["function"]))
        else:
            items.append(msg)
    (tool,) = view["tools"]
    return fingerprint(
        dict(
            model="gpt-6.2-sol",
            input=items,
            tools=[dict(type="function", strict=False, **tool["function"])],
            max_output_tokens=4096,
            reasoning={"effort": "medium"},
            store=False,
            include=["reasoning.encrypted_content"],
        )
    )


def histories(root):
    """Yield only public prefixes that match the original CLI captures."""
    study()
    lock = json.loads((HERE / "study.json").read_bytes())
    template = json.loads((HERE / "template.json").read_bytes())
    public = (HERE.parents[1] / "cross-agent" / "public.jsonl").read_bytes()
    goals = {v["id"]: v["goal"] for v in map(json.loads, public.splitlines())}
    prompts = {v["case"]: v["prompt_sha256"] for v in rows("tasks")}
    for case in NODES:
        prompt = goals[case] + "\n\n" + (root / case / "problem.txt").read_bytes().decode("utf-8")
        require(
            hashlib.sha256(prompt.encode()).hexdigest() == prompts[case], f"{case}: issue text changed"
        )
        data = history(case, prompt, (root / case / "source.py").read_bytes().decode("utf-8"), template)
        require(fingerprint(data) == lock["prefixes"][case], f"{case}: different history")
        yield case, data


def rebuild(root):
    lock = json.loads((HERE / "study.json").read_bytes())
    for case, data in histories(root):
        for arm in ARMS:
            digest = request_digest(arm, condition(case, data, arm))
            require(digest == lock["mock_requests"][case][arm], f"{case}: different {arm} payload")
        print(case, fingerprint(data), "3/3 request digests matched")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("inputs", type=Path, help="directory with CASE/problem.txt and CASE/source.py")
    rebuild(parser.parse_args().inputs)
