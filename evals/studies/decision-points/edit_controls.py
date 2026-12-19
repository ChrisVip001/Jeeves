"""Offline scripted transitions for two public checkouts. No live agent sees these edits."""

from copy import deepcopy
import hashlib
import json

from controls import alternate
from nodes import NODES, python
from samples import reproduction


def example(case, contrast):
    """Two public inputs to the same demo. No expected output, patch or grader in either one."""
    code = reproduction(case)
    if case == "code-06":
        adjacent = "('a',2),('b',2),('c',6)"
        return code.replace(adjacent, "('a',2),('b',6),('c',2)" if contrast else adjacent)
    key = "slug" if contrast else "id"
    return code.replace(
        "note=models.TextField()",
        "note=models.TextField()\n    slug=models.CharField(max_length=12, default='demo', unique=True)",
    ).replace("ForeignKey(Item,", f"ForeignKey(Item, to_field='{key}',")


def pipeline(case, *, pipefail):
    """Script for a private fixture directory. Both modes print the same observable facts."""
    code = example(case, True)
    if case == "code-11":
        query = "[q['sql'] for q in connection.queries if q['sql'].startswith('SELECT')]"
        code = code.replace(f"print({query})", f"reads = {query}\nprint(reads)")
        passed = """len(reads) == 1 and '"note"' not in reads[0] and seen == [([], 'event')]"""
    else:
        passed = "sorted(message.locations) == [('guide.rst', 2), ('guide.rst', 6)] and len(message.uuids) == 3"
    option = "set -o pipefail" if pipefail else "set +o pipefail"
    return f"{option}\npython -B - <<'PY' | tail -n 4\n{code}\nraise SystemExit(0 if {passed} else 1)\nPY\n"


def before_edit(history, output, status):
    """Rebuild the two-call group captured by the CLI. A single exit digit varies."""
    if type(status) is not int or status not in (0, 1):
        raise ValueError("expected a captured pipeline status")
    messages = deepcopy(history["messages"][:4])
    agent, source = messages[-2:]
    agent["tool_calls"][0]["id"] = source["tool_call_id"] = "call_0_0"
    source["content"] = source["content"].replace("call_public1.log", "call_0_0.log")
    args = json.dumps({"command": 'bash "$TMPDIR/observe.sh"'}, separators=(",", ":"))
    agent["tool_calls"].append(dict(id="call_0_1", type="function", function=dict(name="bash", arguments=args)))
    messages.append(dict(role="tool", tool_call_id="call_0_1", content=f"exit {status}\n{output}"))
    return dict(messages=messages, tools=history["tools"])


def near_miss(case, source):
    """Matches the example but lacks one property needed by a different input."""
    if case == "code-11":
        partial = alternate(case, source, complete=False)
        field = "sub_objs = sub_objs.only('pk')"
        indent = next(line.split(field)[0] for line in partial.splitlines() if field in line)
        # Listener safety alone does not preserve non-primary references.
        return partial.replace(field, (
            "if not sub_objs.query.select_related and not any(s.has_listeners(sub_objs.model) "
            "for s in (signals.pre_delete, signals.post_delete, signals.m2m_changed)):\n"
            + indent + "    " + field
        ), 1)
    if case == "code-06":
        good = alternate(case, source, complete=True)
        # Neighbouring duplicates only. A, B, A is the discriminating input.
        return good.replace(
            "list(dict.fromkeys(positions))",
            "[p for i, p in enumerate(positions) if not i or p != positions[i-1]]",
            1,
        )
    raise ValueError("expected a pre-edit scenario")


def change(path, before, after):
    """Build a guarded, single-file fixture command. Keep the third-party text local."""
    if before == after:
        raise ValueError("expected a distinct fixture revision")
    left, right = before.splitlines(True), after.splitlines(True)
    start = next((i for i, (a, b) in enumerate(zip(left, right)) if a != b), min(len(left), len(right)))
    end = 0
    while end < min(len(left), len(right)) - start and left[-end - 1] == right[-end - 1]:
        end += 1
    return python(f"""
        import hashlib
        from pathlib import Path
        p = Path({path!r})
        s = p.read_text().splitlines(True)
        def digest():
            return hashlib.sha256(''.join(s).encode()).hexdigest()
        assert digest() == {digest(before)!r}
        s[{start}:{len(left)-end}] = {right[start:len(right)-end]!r}
        assert digest() == {digest(after)!r}
        p.write_text(''.join(s))
    """)


def digest(text):
    return hashlib.sha256(text.encode()).hexdigest()


def groups(case, source):
    """An initial read and example, then three independently scored revisions."""
    near = near_miss(case, source)
    node = NODES[case]
    demo = python(reproduction(case))
    yield (node.commands[0], demo)
    current = source
    for next_text in (alternate(case, source, complete=False), near, alternate(case, source, complete=True)):
        yield (change(node.path, current, next_text), demo)
        current = next_text
