import hashlib
import json
from pathlib import Path
import shutil
import tempfile
import unittest

from public_trace import PublicTrace


class TraceTests(unittest.TestCase):
    def test_wrong_first_edit_then_repair_revert_and_final_unanswered_group(self):
        with tempfile.TemporaryDirectory() as temp:
            base = Path(temp) / "base"
            base.mkdir()
            src = "source.py"
            initial = b"return unmodified_result"
            (base / src).write_bytes(initial)
            work = Path(temp) / "work"
            shutil.copytree(base, work)
            before = {src: ((work / src).stat().st_mode & 0o777, hashlib.sha256(initial).hexdigest())}

            def classify(before, after):
                return ([src] if after[src] != before[src] else []), list(after.keys() - before.keys())

            trace = PublicTrace(work, before, classify)
            visits = []
            def score(files):
                visits.append(files[src])
                return dict(official="check", verified=files[src] == b"correct")

            for n, content in enumerate([initial, b"wrong", b"correct", b"wrong", b"correct"], 1):
                trace.capture()
                evidence = [dict(role="tool", content=initial.decode())] if n in (2, 3) else []
                trace.replied(evidence, {"tool_calls": [{"id": str(n)}]},
                              dict(n=n, input=10, cached=0, output=2, proposed=1, stop="tool_calls"), {})
                (work / src).write_bytes(content)
            for n in (2, 3):
                trace.event(json.dumps(dict(type="tool_start", id=str(n), command="python -m pytest")), n)
                trace.event(json.dumps(dict(type="tool_end", id=str(n), ok=False, status="exit 1",
                                            output="ModuleNotFoundError: internal")), n + .02)
            self.assertFalse(visits)
            report = trace.finish(base, [src], [], "@@ x\n-" + initial.decode(), score)
            self.assertEqual(visits, [b"wrong", b"correct"])
            self.assertEqual([report[f] for f in ("first_related", "first_edit", "first_verified")], [2, 2, 3])
            self.assertEqual(report["steps"][2]["old_source"], 1)
            self.assertTrue(report["final_verified"])
            self.assertFalse(report["first_edit_verified"])
            self.assertEqual(report["after_tokens"], 24)
            self.assertEqual([r["result"] for r in report["actions"]], ["startup"] * 2)
            self.assertEqual([r["output_id"] for r in report["actions"]], [1, 1])
            for secret in ("internal", "unmodified_result", "pytest", "wrong"):
                self.assertNotIn(secret, json.dumps(report))

    def test_out_of_scope_never_graded_or_followed(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            trace = PublicTrace(root, {}, lambda _, after: ([], list(after)))
            trace.replied([], {}, dict(n=1, input=1, cached=0, output=1, proposed=1, stop="length"), {})
            (root / "loop").symlink_to(root)
            report = trace.finish(root, [], [], "", self.fail)
            self.assertEqual(report["steps"][0]["scope"], "scope")
            self.assertIsNone(report["first_verified"])
