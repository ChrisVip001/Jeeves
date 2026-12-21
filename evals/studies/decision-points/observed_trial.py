"""Meter an already isolated General run. The caller owns isolation, authorization and grading."""

import hashlib

from controls import assess
from edit_path import Evidence, Revisions, summarize
from flash_trial import OUTPUT, FlashTrial
from nodes import NODES


def pairing(message):
    """Private in-memory check that a receipt follows the original native reply."""
    calls = message.get("tool_calls") or []
    if message.get("role") != "assistant" or any(c["function"]["name"] != "bash" for c in calls):
        raise ValueError("unexpected assistant action")
    ids = [c["id"] for c in calls]
    if len(set(ids)) != len(ids) or any(not isinstance(v, str) or not v for v in ids):
        raise ValueError("invalid call ids")
    reasoning = (message.get("reasoning_content") or "").encode()
    return ids, hashlib.sha256(reasoning).digest()


class ObservedTrial:
    """One public task. Call complete once per CLI request, then finish after the CLI exits.

    snapshot() returns (scope, changed paths, diff). No grading input or reference is
    accepted until finish(). The observation stream never enters the provider payload.
    """

    def __init__(self, case, started, snapshot):
        if case not in NODES:
            raise ValueError("unknown public fixture")
        self.case = case
        self.meter = FlashTrial(started)
        self.snapshot = snapshot
        self.steps = []
        self.evidence = Evidence()
        self.revisions = Revisions()
        self.previous = None
        self.blocked = None
        self.answered = False
        self.finished = False

    def _capture(self):
        if len(self.steps) > len(self.revisions.history):
            state, paths, patch = self.snapshot()
            self.revisions.record(len(self.steps), state, patch)
            self.steps[-1].update(scope=state, revision=self.revisions.history[-1],
                                  files=len(paths), target=NODES[self.case].path in paths)

    def complete(self, body, secret, local_token):
        if self.finished or self.blocked is not None:
            raise RuntimeError("trial closed")
        event = dict(step=len(self.steps) + 1, stage="local", sent=False)
        self.blocked = event
        try:
            messages = body["messages"]
            if self.previous is not None:
                ids, _ = self.previous
                # A cut-off answer has no tool receipts to pair. Stop locally, without resubmitting it.
                if not ids and self.steps[-1]["stop"] == "length" and self.meter.outputs == OUTPUT:
                    raise ValueError("limit")
                tail = messages[-len(ids) - 1:]
                if (not ids or len(tail) != len(ids) + 1 or pairing(tail[0]) != self.previous
                        or any(m.get("role") != "tool" for m in tail[1:])
                        or [m.get("tool_call_id") for m in tail[1:]] != ids):
                    raise ValueError("unpaired history")
            self._capture()
            reply = self.meter.complete(body, secret, local_token, event)
            choice, = reply["choices"]
            self.previous = pairing(choice["message"])
            content = choice["message"].get("content")
            self.answered = bool(choice["finish_reason"] == "stop" and not self.previous[0]
                                 and isinstance(content, str) and content.strip())
            self.evidence.observe(messages)
            self.steps.append(dict(event, proposed=len(self.previous[0]), stop=choice["finish_reason"]))
            self.blocked = None
            return reply
        finally:
            if self.blocked is not None:
                self.meter.close()

    def finish(self, base, production, tests, reference, score, sandbox, *, completed):
        if self.finished:
            raise RuntimeError("already graded")
        self.finished = True
        self.meter.close()
        self._capture()  # Include the final group even if the next request failed or never arrived.
        anchors, observations = self.evidence.measure(base, production, tests, reference)
        if len(self.steps) != len(observations):
            raise ValueError("missing observation")
        for step, facts in zip(self.steps, observations):
            step.update(facts)
        grades = self.revisions.grades(lambda patch: assess(self.case, patch, score, sandbox))
        result = summarize(anchors, self.steps, grades)
        # Only the offline grader knows when the tree first passed. Include the
        # final answer and any later regressions, even on an undelivered run.
        edit, passed = result["first_edit"], result["first_verified"]
        result["first_edit_verified"] = edit == passed if edit is not None else None
        result["after_first_pass"] = None
        if passed is not None:
            tail = self.steps[passed:]
            result["after_first_pass"] = dict(
                replies=len(tail), calls=sum(s["proposed"] for s in tail),
                **{key: sum(s[key] for s in tail) for key in ("input", "cached", "output")},
            )
        return dict(result, steps=self.steps, blocked=self.blocked, anchors=anchors, grades=grades,
                    delivered=bool(completed and not self.blocked and self.answered and result["final_verified"]))
