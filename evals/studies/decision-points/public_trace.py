"""Read-only public trial observer. No provider, credential, or benchmark answers here."""
import hashlib
import json
import os
import re
import stat
import time

from edit_path import Evidence, Revisions, summarize
from signals import Signals


def index(root):
    """Track additions, removals, chmod, replacements and non-regular files without following links."""
    entries, pending = {}, [""]
    while pending:
        folder = pending.pop()
        with os.scandir(root / folder) as items:
            for item in items:
                path = folder + item.name
                if item.is_dir(follow_symlinks=False):
                    pending.append(path + "/")
                else:
                    s = item.stat(follow_symlinks=False)
                    entries[path] = (s.st_mode, s.st_ino, s.st_size, s.st_mtime_ns, s.st_ctime_ns)
    return entries


class PublicTrace:
    """One step per model reply. Compare the tree at the next request or on CLI exit."""

    def __init__(self, work, before, classify):
        self.work, self.before, self.classify = work, before, classify
        self.initial = index(work)
        self.evidence = Evidence()
        self.revisions = Revisions()
        self.patches, self.steps, self.proposals, self.events = {}, [], {}, []
        self.observer_ms = 0

    def capture(self):
        if len(self.steps) == len(self.revisions.history):
            return
        start = time.monotonic()
        now = index(self.work)
        after, changed = {}, {}
        for path, attrs in now.items():
            if self.initial.get(path) == attrs:
                after[path] = self.before[path]
            elif stat.S_ISREG(attrs[0]):
                data = (self.work / path).read_bytes()
                after[path] = stat.S_IMODE(attrs[0]), hashlib.sha256(data).hexdigest()
                if after[path] != self.before.get(path):
                    changed[path] = data
            else:
                after[path] = "special", None
        paths, violations = self.classify(self.before, after)
        key = ""
        state = "scope" if violations else "stale"
        if paths and not violations:
            state = "candidate"
            key = json.dumps(sorted((p, after[p]) for p in paths))
            self.patches.setdefault(key, {p: changed[p] for p in paths})
        self.revisions.record(len(self.steps), state, key)
        self.steps[-1].update(revision=self.revisions.history[-1], scope=state, files=len(paths))
        self.observer_ms += (time.monotonic() - start) * 1000

    def replied(self, messages, message, request, usage):
        self.evidence.observe(messages)
        step = {k: request[k] for k in ("n", "input", "cached", "output", "proposed", "stop")}
        step["reasoning"] = (usage.get("completion_tokens_details") or {}).get("reasoning_tokens")
        self.steps.append(step)
        for call in message.get("tool_calls") or []:
            self.proposals[call["id"]] = step["n"]

    def event(self, raw, elapsed):
        # A dedicated pipe reader timestamps CLI events. Never retain reasoning or answer text.
        event = json.loads(raw)
        if event["type"] in ("tool_start", "tool_end"):
            self.events.append((round(elapsed * 1000, 3), event))

    def actions(self):
        signals = Signals(None, [])
        for at, event in self.events:
            ident = event["id"]
            if event["type"] == "tool_start":
                cmd = event["command"]
                signals.begin(ident, cmd)
                item = signals.pending[ident]
                item.update(step=self.proposals[ident], start_ms=at, end_ms=None, status=None,
                            replace=bool(re.search(r'JEEVES_EXECUTABLE[}"]*\s+replace\s', cmd)),
                            chained="&&" in cmd)
                if item["replace"]:
                    item["intent"] = "write"
            else:
                signals.end(ident, event["output"], event["ok"])
                signals.pending[ident].update(end_ms=at, status=event["status"])
        for row in signals.rows:
            del row["delivered_to_model"], row["new_tests"]
        return signals.rows

    def finish(self, base, production, tests, reference, score):
        """Only after exit. score gets a distinct in-scope patch in memory, never the live workspace."""
        self.capture()
        anchors, observations = self.evidence.measure(base, production, tests, reference)
        for row, obs in zip(self.steps, observations, strict=True):
            row.update(obs)
        grades = self.revisions.grades(lambda key: score(self.patches[key]))
        result = summarize(anchors, self.steps, grades)
        edit, passed = result["first_edit"], result["first_verified"]
        result["first_edit_verified"] = edit == passed if edit else None
        if passed:
            tail = self.steps[passed:]
            result.update(after_replies=len(tail), after_proposed=sum(s["proposed"] for s in tail),
                          after_tokens=sum(s["input"] + s["output"] for s in tail))
        return dict(result, anchors=anchors, observer_ms=round(self.observer_ms, 3),
                    actions=self.actions(), steps=self.steps, grades=grades)
