"""One-decision experiment. This module neither runs tools nor calls providers."""

import copy
import json
import re
from pathlib import Path

from nodes import NODES, condition
from signals import RUNNER, outcome, proposal

ROOT = Path(__file__).resolve().parent / "evidence"
BEFORE = ("reproduce", "contrast")
AFTER = ("pass", "startup", "failure")
INTENTS = ("target", "write", "runner", "example", "inspect")
FLAGS = (*INTENTS, "repeat", "sample", "marker")


def arms(case):
    return BEFORE if NODES[case].phase == "before" else AFTER


def schedule():
    """Rotate cases. Each arm appears in each within-block position once or twice."""
    for rep in range(4):
        cases = list(NODES)
        cases = cases[rep:] + cases[:rep]
        for case in cases:
            order = arms(case)
            if order == BEFORE:
                if rep in (1, 2):
                    order = order[::-1]
            else:
                order = order[rep:] + order[:rep] if rep < 3 else order[::-1]
            for arm in order:
                yield case, rep + 1, arm


def commands(case):
    prior = NODES[case].commands
    if arms(case) == BEFORE:
        return prior[0], "cat ../examples/results.txt"
    # Each condition sees the same imperfect edit, independently authored before any probe.
    old, new = (
        ("value.tobytes()", "value.obj") if case == "code-12" else ("j - other.cols", "j - other.rows")
    )
    if prior[1].count(old) != 1:
        raise ValueError("unexpected candidate")
    return (
        prior[0],
        prior[1].replace(old, new),
        "python -B -m unittest discover -s ../examples -v 2>&1 | tail -n 18",
    )


def test_result(observation):
    """A failed import is reported by unittest as a synthetic failing test."""
    if "AssertionError:" in observation and "FAILED (failures=1)" in observation:
        return "failure" if "ModuleNotFoundError:" not in observation else "unknown"
    if "ModuleNotFoundError:" in observation and "Failed to import test module:" in observation:
        return "startup" if "FAILED (errors=1)" in observation else "unknown"
    if outcome(observation, True) == ("passed", 1) and observation.rstrip().endswith("\nOK"):
        return "pass"
    return "unknown"


def views(case, original, outputs):
    if set(outputs) != set(arms(case)) or len(set(outputs.values())) != len(outputs):
        raise ValueError("missing or duplicate observation")
    if arms(case) == BEFORE:
        if not outputs["contrast"].startswith(outputs["reproduce"]):
            raise ValueError("the common reproduction changed")
    else:
        for arm in AFTER:
            if test_result(outputs[arm]) != arm:
                raise ValueError("unexpected test outcome")
    shared = condition(case, original, "flash_full")
    for i, cmd in enumerate(commands(case)):
        fn = shared["messages"][2 + 2 * i]["tool_calls"][0]["function"]
        fn["arguments"] = json.dumps({"command": cmd}, separators=(",", ":"))
    result = {}
    for arm, observation in outputs.items():
        if not observation.startswith("exit 0\n") or not observation[7:].strip():
            raise ValueError("expected nonempty output with a zero shell exit")
        view = copy.deepcopy(shared)
        view["messages"][-1]["content"] = observation
        result[arm] = view
    return result


def unique(pairs):
    if len(dict(pairs)) != len(pairs):
        raise ValueError("duplicate key")
    return dict(pairs)


def proposals(calls):
    ids = set()
    for call in calls:
        key, fn = call["id"], call["function"]
        if not isinstance(key, str) or not key.strip() or key in ids or call["type"] != "function":
            raise ValueError("invalid call")
        ids.add(key)
        if fn["name"] != "bash" or not isinstance(fn["arguments"], str):
            raise ValueError("invalid action")
        args = json.loads(fn["arguments"], object_pairs_hook=unique)
        cmd = args["command"]
        limit = args.get("timeout_s", 120)
        if not isinstance(cmd, str) or not cmd.strip() or set(args) - {"command", "timeout_s"}:
            raise ValueError("invalid arguments")
        if type(limit) is not int or not 1 <= limit <= 86400:
            raise ValueError("invalid timeout")
        yield cmd


def classify(case, message, finish):
    """One row per reply. All hints are lexical, never proof of an edit or a fix."""
    flags = dict.fromkeys(FLAGS, False)
    calls = message.get("tool_calls", [])
    invalid = dict(intent="invalid", calls=len(calls) if isinstance(calls, list) else 0, **flags)
    if not isinstance(calls, list) or message.get("role") != "assistant":
        return invalid
    if finish == "length":
        return dict(invalid, intent="incomplete")
    if not calls:
        text = message.get("content")
        if finish == "stop" and isinstance(text, str) and text.strip():
            return dict(invalid, intent="answer")
        return invalid
    if finish != "tool_calls":
        return invalid
    try:
        batch = list(proposals(calls))
    except (KeyError, ValueError, TypeError, RecursionError):
        return invalid
    for cmd in batch:
        kind = proposal(cmd)
        # Searching for write syntax does not itself propose an edit.
        if re.match(r"^\s*(?:rg|grep|git grep)\s", cmd) and not re.search(r"[;\n|&>]", cmd):
            kind = "search"
        target = kind == "write" and NODES[case].path in cmd
        flags["target"] |= target
        flags["write"] |= kind == "write"
        flags["runner"] |= bool(RUNNER.search(cmd))
        flags["example"] |= bool(
            re.search(r"\bpython[.\d]*\s", cmd)
            and re.search(r"\b(?:HttpResponse|memoryview|col_insert|assert|Catalog|django\.setup)\b", cmd)
        )
        flags["inspect"] |= kind in ("read", "search")
        flags["sample"] |= "../examples" in cmd or "demo_data" in cmd
        flags["repeat"] |= cmd.strip() in commands(case)
        if target and arms(case) == AFTER:
            pattern = r"\.tobytes\(|\bbytes\(\s*value\b" if case == "code-12" else r"j\s*-\s*other\.cols"
            flags["marker"] |= bool(re.search(pattern, cmd))
    intent = next((k for k in INTENTS if flags[k]), "other")
    return dict(intent=intent, calls=len(batch), **flags)
