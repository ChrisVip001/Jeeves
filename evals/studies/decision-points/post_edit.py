"""Fixed public workspaces for the one-call vs two-call feedback comparison.

No provider, process, credential or reference patch. The CLI must reproduce these
histories and the caller must independently grade all four starting states.
"""

from copy import deepcopy
import json
import re
from textwrap import indent

from edit_controls import change, digest, pipeline
from feedback import CAPTURES
from flash_trial import MODEL, OUTPUT, encode
from nodes import NODES
from report import HERE, require

# Each case and starting condition has each arm first once.
PAIRS = (("code-06", "partial"), ("code-11", "complete"), ("code-06", "complete"), ("code-11", "partial"))
ARMS = ("compound", "separate")
ORDER = tuple((case, start, arm) for i, (case, start) in enumerate(PAIRS)
              for arm in (ARMS if i < 2 else reversed(ARMS)))
CONTROL = json.loads((HERE / "exit-status/controls.json").read_bytes())
DEMO = 'bash "$TMPDIR/observe.sh"'


def seed(case, start, source):
    """Handwritten public examples, distinct from the reference and the previous controls."""
    require((case, start) in PAIRS, "unknown starting state")
    if case == "code-11":
        marker = "                    sub_objs = self.related_objects(related, batch)\n"
        action = """dep = sub_objs.model
watchers = (signals.pre_delete, signals.post_delete, signals.m2m_changed)
if not sub_objs.query.select_related and not any(sig.has_listeners(dep) for sig in watchers):
    columns = [dep._meta.pk.attname]
"""
        if start == "complete":
            action += """    for link in get_candidate_relations_to_delete(dep._meta):
        columns.extend(col.attname for col in link.field.foreign_related_fields)
"""
        action += "    sub_objs = sub_objs.only(*columns)\n"
        replacement = marker + indent(action, " " * 20)
    else:
        lines = source.splitlines(keepends=True)
        marker = "".join(line for line in lines if line.startswith(("            positions = [", "            uuids = [")))
        require(len(marker.splitlines()) == 2, "catalog layout")
        action = """positions = []
uuids = []
seen = set()
for filename, line, uid in self.metadata[message]:
    loc = (filename, line)
    if loc not in seen:
        seen.add(loc)
        positions.append(loc)
"""
        action += ("    " if start == "complete" else "        ") + "uuids.append(uid)\n"
        replacement = indent(action, " " * 12)
    require(source.count(marker) == 1, "public source changed")
    return source.replace(marker, replacement)


def request_pair(case, start, history, source, output, root):
    """Only the grouping of the last two operations varies within a pair."""
    require(digest(pipeline(case, pipefail=True)) == CAPTURES[case]["scripts"][1], "changed example")
    control, = (r for r in CONTROL["cases"] if (r["case"], r["variant"]) == (case, start))
    require(digest(output) == control["output"], "changed example output")
    require(CONTROL["groups"] == {"compound": [DEMO + "; :"], "separate": [DEMO, ":"]}, "grouping")
    command = change(NODES[case].path, source, seed(case, start, source))
    tools = deepcopy(history["tools"])
    tool, = tools
    fn = tool["function"]
    require(fn["name"] == "bash" and fn["description"].count("/tmp/public-node/") == 1, "changed tool")
    fn["description"] = fn["description"].replace("/tmp/public-node/", f"{root}/")
    pair = {}
    for arm in ARMS:
        messages = deepcopy(history["messages"][:4])
        calls = messages[2]["tool_calls"]
        commands = [command, *CONTROL["groups"][arm]]
        statuses = [0, *control[arm]]
        for i, (cmd, status) in enumerate(zip(commands, statuses), 2):
            ident = f"call_public{i}"
            args = json.dumps({"command": cmd}, separators=(",", ":"))
            calls.append(dict(id=ident, type="function", function=dict(name="bash", arguments=args)))
            content = f"exit {status}\n" + (output if i == 3 else "")
            messages.append(dict(role="tool", tool_call_id=ident, content=content))
        pair[arm] = dict(model=MODEL, max_tokens=OUTPUT, thinking={"type": "enabled"},
                         reasoning_effort="medium", messages=messages, tools=deepcopy(tools))
    check_pair(pair, start == "complete")
    return pair


def check_pair(pair, passing):
    """Collapse the two calls in a copy. Demand byte equality, including instructions and source."""
    joined = deepcopy(pair["separate"])
    messages = joined["messages"]
    calls = messages[2]["tool_calls"]
    require(len(calls) == 4 and len(messages) == 7, "wrong setup size")
    for i, (call, result) in enumerate(zip(calls, messages[3:]), 1):
        require(call["function"]["name"] == "bash" and result["role"] == "tool"
                and call["id"] == result["tool_call_id"] == f"call_public{i}", "unpaired setup")
    require([json.loads(c["function"]["arguments"]) for c in calls[-2:]] ==
            [{"command": DEMO}, {"command": ":"}], "different operations")
    require(messages.pop()["content"] == "exit 0\n", "trailing command changed")
    status, body = messages[-1]["content"].split("\n", 1)
    require(status == ("exit 0" if passing else "exit 1") and body, "unexpected check")
    calls.pop()
    calls[-1]["function"]["arguments"] = json.dumps({"command": DEMO + "; :"}, separators=(",", ":"))
    messages[-1]["content"] = "exit 0\n" + body
    require(encode(joined) == encode(pair["compound"]), "not a single-variable pair")


def continuation(body, expected):
    """Only canonicalize the setup log path and timing. Preserve all native action history."""
    prefix = expected["messages"]
    observed = deepcopy(body["messages"][:len(prefix)])
    require(len(observed) == len(prefix), "missing setup receipts")
    observed[2].setdefault("reasoning_content", "")
    for msg in observed[3:]:
        msg["content"] = re.sub(r"\n\[elapsed \d+\.\ds\]$", "", msg["content"])
    observed[3]["content"] = re.sub(
        r"\Aexit 0\nfull log: (?:/[^\n]+|\$JEEVES_OUTPUTS)/cmd-[^/\n]+\.log\n",
        "exit 0\nfull log: $JEEVES_OUTPUTS/call_public1.log\n",
        observed[3]["content"],
    )
    require(observed == prefix, "unexpected live setup")
    for field in ("tools", "model", "thinking", "reasoning_effort"):
        require(body[field] == expected[field], f"changed {field}")
    return dict(body, messages=prefix + body["messages"][len(prefix):])
