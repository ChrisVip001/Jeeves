"""Read-only observation of public coding tasks. Grade revisions after the CLI exits."""

from collections import Counter
import hashlib
import re

from signals import RUNNER, line_key, proposal


def category(command):
    if RUNNER.search(command):
        return "test"
    if re.match(r"^\s*(?:rg|grep|git grep)\s", command) and not re.search(r"[&;\n|>]", command):
        return "search"
    return proposal(command)


def lines(text):
    """Comparable line identities for bare, numbered and path-prefixed listings."""
    for line in text.splitlines():
        if key := line_key(line):
            yield key


def old_lines(diff):
    hunk = False
    for line in diff.splitlines():
        if line.startswith("diff --git"):
            hunk = False
        elif line.startswith("@@ "):
            hunk = True
        elif hunk and line[:1] in ("-", " "):
            yield from lines(line[1:])


class Evidence:
    """Retain non-text local identities only. No reference patch is needed while running."""

    def __init__(self):
        self.receipts = []

    def observe(self, messages):
        batch = []
        for part in reversed(messages):
            if part["role"] != "tool":
                break
            batch.append(set(lines(part["content"])))
        self.receipts.append(batch[::-1])

    def measure(self, base, production, tests, reference):
        """Call once after a run. A receipt counts only when its request got a reply."""
        keys = set().union(*(v for group in self.receipts for v in group))
        candidates = set(old_lines(reference))
        source, test = Counter(), set()
        for name in production:
            source.update(k for k in lines((base / name).read_text(errors="replace")) if k in keys or k in candidates)
        for name in tests:
            test.update(k for k in lines((base / name).read_text(errors="replace")) if k in keys)
        anchors = {v for v in candidates if source[v] == 1}
        seen, steps = set(), []
        for batch in self.receipts:
            visible = set().union(*batch)
            fresh = visible - seen
            seen.update(visible)
            steps.append(dict(
                anchors=len(seen & anchors), new_anchors=len(fresh & anchors),
                new_source=sum(k in source for k in fresh), new_tests=len(fresh & test),
                old_source=sum(k in source for k in visible - fresh),
            ))
        return len(anchors), steps


class Revisions:
    """Index the entire workspace after each reply's action group, including the last one."""

    def __init__(self):
        self.states = {("stale", ""): 0}
        self.history = []
        self.changes = []

    def record(self, step, state, diff):
        if state not in ("stale", "scope", "candidate") or (state == "candidate") != bool(diff):
            raise ValueError("invalid revision")
        if step != len(self.history) + 1:
            raise ValueError("missing or duplicated action group")
        identity = state, hashlib.sha256(diff.encode()).hexdigest() if diff else ""
        if identity not in self.states:
            self.states[identity] = len(self.states)
            self.changes.append((state, diff))
        self.history.append(self.states[identity])

    def grades(self, check):
        """Never grade an out-of-scope patch. Reverts reuse the grade of the exact diff."""
        results = [dict(official="stale", verified=False)]
        for state, diff in self.changes:
            results.append(check(diff) if state == "candidate" else dict(official="scope", verified=False))
        return results


def summarize(anchors, steps, grades):
    def first(criterion):
        return next((i for i, row in enumerate(steps, 1) if criterion(row)), None)

    located = first(lambda s: anchors > 0 and s["anchors"] == anchors)
    changed = first(lambda s: grades[s["revision"]]["official"] not in ("scope", "stale"))
    correct = first(lambda s: grades[s["revision"]]["verified"])
    end = correct - 1 if correct else len(steps)
    gap = steps[located - 1 : end] if located else []
    # Output of action i is visible only to decision i+1. Never count a lost response as a read.
    followups = steps[located : min(end + 1, len(steps))] if located and gap else []
    return dict(
        first_related=first(lambda s: s["anchors"] > 0),
        located=located,
        first_edit=changed,
        first_verified=correct,
        final_verified=bool(steps and grades[steps[-1]["revision"]]["verified"]),
        gap=len(gap) if located else None,
        gap_tokens=sum(t["input"] + t["output"] for t in gap) if located else None,
        observations=len(followups),
        no_new_matches=sum(not (s["new_source"] or s["new_tests"]) for s in followups),
    )
