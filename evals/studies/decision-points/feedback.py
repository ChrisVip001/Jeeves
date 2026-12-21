"""Public first-edit experiment. Only the status of the captured example varies."""

from copy import deepcopy
import json
import re

from edit_controls import before_edit, digest, pipeline
from flash_trial import MODEL, OUTPUT, encode
from nodes import fingerprint
from report import HERE, require

# Reverse the order for the second case. This small pilot cannot estimate sampling variance.
ORDER = (("code-11", 0), ("code-11", 1), ("code-06", 1), ("code-06", 0))
CAPTURES = {r["case"]: r for r in json.loads((HERE / "first-edit/pipeline.json").read_bytes())}


def paired_requests(case, history, root):
    """Reconstruct the exact first model requests, including the real, shared working path."""
    item = CAPTURES[case]
    pair = []
    for status in (0, 1):
        require(digest(pipeline(case, pipefail=bool(status))) == item["scripts"][status], "changed demo")
        view = before_edit(history, item["example_output"], status)
        require(fingerprint(view) == item["normalized_prefixes"][status], "changed prefix")
        view["tools"] = deepcopy(view["tools"])
        tool, = view["tools"]
        fn = tool["function"]
        require(fn["name"] == "bash" and fn["description"].count("/tmp/public-node/") == 1, "tool")
        fn["description"] = fn["description"].replace("/tmp/public-node/", f"{root}/")
        pair.append(dict(model=MODEL, max_tokens=OUTPUT, thinking={"type": "enabled"},
                         reasoning_effort="medium", **view))
    a, b = map(encode, pair)
    require(len(a) == len(b) and [(x, y) for x, y in zip(a, b) if x != y] == [(48, 49)], "unpaired")
    return pair


def continuation(body, expected):
    """Check the *actual* CLI history before sending. Preserve the native continuation verbatim.

    Only the scripted pair can have its log path and elapsed time normalized. The runner
    makes the corresponding stable log available to commands in the isolated session.
    """
    prefix = expected["messages"]
    observed = deepcopy(body["messages"][:len(prefix)])
    require(len(observed) == len(prefix) == 5, "missing setup receipts")
    for msg in observed[3:]:
        msg["content"] = re.sub(r"\n\[elapsed \d+\.\ds\]$", "", msg["content"])
    observed[3]["content"] = re.sub(
        r"\Aexit 0\nfull log: (?:/[^\n]+|\$JEEVES_OUTPUTS)/cmd-[^/\n]+\.log\n",
        "exit 0\nfull log: $JEEVES_OUTPUTS/call_0_0.log\n",
        observed[3]["content"],
    )
    if "reasoning_content" not in observed[2]:
        observed[2]["reasoning_content"] = ""
    require(observed == prefix, "initial observation mismatch")
    for key in ("tools", "model", "thinking", "reasoning_effort"):
        require(body[key] == expected[key], f"changed {key}")
    return dict(body, messages=prefix + body["messages"][len(prefix):])
