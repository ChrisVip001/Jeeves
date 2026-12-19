"""Offline evaluator only. Project a command/receipt into non-text observations."""

import hashlib
import re


RUNNER = re.compile(
    r"(?:^|[;&|\n(]|\b(?:then|do)\s)\s*(?:[\w./-]+=\S+\s+)*"
    r"(?:[\w./-]*/)?(?:python[.\d]*\s+(?:-[Bu]\s+)*(?:-m\s+)?)?"
    r"(?:pytest|py\.test|unittest|(?:[\w./-]+/)?runtests\.py)(?=\s|$|[;&|])"
)
WRITE = re.compile(
    r"\b(?:write_text|write_bytes|writelines?|write)\s*\(|\b(?:apply_patch|patch)\s+|"
    r"\b(?:sed|perl)\s+-\w*i|\bopen\([^\n]*?,\s*['\"][wax]|"
    r"(?:^|\s)(?:tee|mv|cp)\s+|(?<![\d=>])>>?\s*(?![&>])(?:[.\w/-]+\.\w+)"
)


def proposal(command):
    """Intent hints only. Only a content comparison can establish an actual edit."""
    if WRITE.search(command):
        return "write"
    if RUNNER.search(command):
        return "test"
    if re.search(r"\b(?:rg|grep|find|ag|git grep)\s", command):
        return "search"
    if re.search(r"\bpython[.\d]*\s", command):
        return "execute"
    if re.search(r"\b(?:sed|cat|head|tail|ls|nl|wc|git|awk|less)\b", command):
        return "read"
    return "other"


def outcome(output, ok):
    """A pipeline can exit zero on a failing runner. Require positive evidence."""
    text = re.sub(r"\x1b\[[0-9;]*m", "", output)
    if re.search(r"(?im)^FAILED(?:\s|$)|\b[1-9]\d* (?:failed|errors?)\b", text):
        return "failed", 0
    if re.search(r"(?im)command not found|ModuleNotFoundError|no tests ran|"
                 r"^ERROR: (?:file|not found|usage)|unrecognized arguments", text):
        return "startup", 0
    counts = [int(v) for v in re.findall(r"\b(\d+) passed\b", text)]
    counts.extend(map(int, re.findall(r"(?ms)^Ran (\d+) tests? in [^\n]*\n\s*OK\b", text)))
    if ok and len(counts) == 1 and counts[0] > 0:
        return "passed", counts[0]
    return ("unknown" if ok else "nonzero"), 0


def line_key(line):
    text = re.sub(r"^(?:[^\n:]+:)?\d+[:\t ]\s*", "", line.strip())
    return hashlib.sha256(text.encode()).digest() if len(text.encode()) >= 12 else None


class Signals:
    """One instance per isolated task. Never serialize the instance or its inputs."""

    def __init__(self, base, files):
        self.test_lines = set()
        self.seen = set()
        self.commands = {}
        self.outputs = {}
        self.rows = []
        self.pending = {}
        for name in files:
            if not (name.endswith(".py") and re.search(r"(^|/)(?:tests?/|testing/|test_)", name)):
                continue
            for line in (base / name).read_text(errors="replace").splitlines():
                if key := line_key(line):
                    self.test_lines.add(key)

    @staticmethod
    def _id(index, value):
        # Only local ordinal equality leaves the evaluator. Do not publish command hashes.
        key = hashlib.sha256(value.encode()).digest()
        return index.setdefault(key, len(index) + 1)

    def begin(self, ident, command):
        item = dict(intent=proposal(command), runner=bool(RUNNER.search(command)),
                    cmd_id=self._id(self.commands, command), result="unconfirmed",
                    checks=0, output_id=0, new_tests=None, delivered_to_model=False)
        self.rows.append(item)
        self.pending[ident] = item

    def end(self, ident, output, ok):
        item = self.pending[ident]
        # Normalize only the harness envelope. Never infer success from shell exit alone.
        output = re.sub(r"\n\[elapsed \d+\.\ds\]$", "", output)
        output = re.sub(r"\A(?:exit \d+\n)?(?:full log: [^\n]+\n)?", "", output)
        item["result"] = "ok" if ok else "nonzero"
        if item["runner"]:
            item["result"], item["checks"] = outcome(output, ok)
        if output.strip():
            item["output_id"] = self._id(self.outputs, output)

    def observe(self, messages):
        """Only called once the provider returned a response for this prefix."""
        tail = []
        for part in reversed(messages):
            if part["role"] != "tool":
                break
            tail.append(part)
        for part in reversed(tail):
            item = self.pending[part["tool_call_id"]]
            if item["delivered_to_model"]:
                raise ValueError("receipt reused")
            lines = {line_key(s) for s in part["content"].splitlines()} & self.test_lines
            item["delivered_to_model"] = True
            item["new_tests"] = len(lines - self.seen)
            self.seen.update(lines)
