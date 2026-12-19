"""Handwritten controls and independent grading for the four pinned public checkouts."""

import difflib
from subprocess import TimeoutExpired

from edge_checks import CHECKS, grade
from nodes import NODES
from report import rows


def alternate(case, source, *, complete):
    """Use only in calibration. No access to the reference patch or model suggestions."""
    lines = source.splitlines(keepends=True)

    def index(fragment, start=0, length=None):
        end = len(lines) if length is None else start + length
        (i,) = [i for i, line in enumerate(lines[start:end], start) if fragment in line]
        return i

    if case == "code-11":
        i = index("sub_objs = self.related_objects(")
        indent = lines[i][: len(lines[i]) - len(lines[i].lstrip())]
        body = "sub_objs = sub_objs.only('pk')\n"
        if complete:
            body = """target = sub_objs.model
listeners = (signals.pre_delete, signals.post_delete, signals.m2m_changed)
if not sub_objs.query.select_related and not any(s.has_listeners(target) for s in listeners):
    link_keys = {key.attname for desc in get_candidate_relations_to_delete(target._meta)
                 for key in desc.field.foreign_related_fields}
    sub_objs = sub_objs.only(target._meta.pk.attname, *link_keys)
"""
        lines[i + 1 : i + 1] = [indent + s for s in body.splitlines(True)]
    elif case == "code-06":
        if complete:
            lines.insert(
                index("positions = [") + 1, "            positions = list(dict.fromkeys(positions))\n"
            )
        else:
            lines.insert(
                index("self.metadata[msg].append("),
                "        if any((a,b) == (origin.source,origin.line) for a,b,_ in self.metadata[msg]):\n"
                "            return\n",
            )
    elif case == "code-12":
        value = "tobytes()" if complete else "obj"
        start = index("class HttpResponse(HttpResponseBase)")
        i = index("def content(self, value)", start, index("class StreamingHttpResponse(") - start)
        lines.insert(i + 1, f"        if isinstance(value, memoryview): value = value.{value}\n")
    elif case == "code-17":
        i = index("def _eval_col_insert")
        j = index("other.cols]", i, 15)
        lines[j] = "            return self[i, j - other." + ("cols" if complete else "rows") + "]\n"
    else:
        raise ValueError("unknown public case")
    return "".join(lines)


def control_patch(case, source, *, complete):
    path = NODES[case].path
    modified = alternate(case, source, complete=complete)
    if source == modified:
        raise ValueError("control did not modify the public input")
    return "".join(
        difflib.unified_diff(source.splitlines(True), modified.splitlines(True), "a/" + path, "b/" + path)
    )


def assess(case, patch, score, sandbox):
    """Apply the identical scoped patch in two fresh, network-denied grading copies.

    score(case, patch) provides the frozen target, controls and exit status.
    sandbox(case, patch, source) runs the supplemental program via stdin.
    Neither callback is the model's workspace. The caller handles scope and delivery.
    """
    if case not in CHECKS or not isinstance(patch, str):
        raise ValueError("expected a public task and a scoped text patch")
    expected = next(int(t["controls"]) for t in rows("tasks") if case == t["case"])
    try:
        base = score(case, patch)
    except (OSError, TimeoutExpired):
        return grade(case, "blocked", None)
    if (
        not isinstance(base, dict)
        or type(base.get("required")) is not int
        or base["required"] != expected
        or type(base.get("target")) is not bool
        or type(base.get("regressions")) is not int
        or not 0 <= base["regressions"] <= expected
        or base.get("status") not in ("exit 0", "exit 1")
    ):
        return grade(case, "blocked", None)
    passed = base["status"] == "exit 0" and base["target"] and base["regressions"] == expected
    result = grade(
        case,
        "passed" if passed else "failed_tests",
        lambda source: sandbox(case, patch, source),
    )
    return dict(
        result,
        target=int(base["target"]),
        controls=base["regressions"],
        required=expected,
        exit=base["status"],
    )
