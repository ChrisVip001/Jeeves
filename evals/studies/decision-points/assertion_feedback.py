"""Two views of the same public demo run. No change to subsequent model calls."""

from copy import deepcopy

from edit_controls import example
from flash_trial import encode
from post_edit import PAIRS, continuation, request_pair
from report import require

ARMS = ("raw", "assertion")
ORDER = tuple((case, start, arm) for i, (case, start) in enumerate(PAIRS)
              for arm in (ARMS if i < 2 else reversed(ARMS)))


def script(case):
    """Execute the same example, assertions and exit logic in both branches."""
    code = example(case, True)
    if case == "code-11":
        query = "[q['sql'] for q in connection.queries if q['sql'].startswith('SELECT')]"
        require(code.count(f"print({query})") == 1, "unknown example")
        code = code.replace(f"print({query})", f"reads = {query}\nprint(reads)")
        checks = """    def test_delete_queries(self):
        self.assertEqual(len(reads), 1)
        self.assertNotIn('"note"', reads[0])
        self.assertEqual(seen, [([], 'event')])"""
    else:
        checks = """    def test_message_metadata(self):
        self.assertEqual(sorted(message.locations), [('guide.rst', 2), ('guide.rst', 6)])
        self.assertEqual(len(message.uuids), 3)"""
    return f"""python -B - <<'PY'
{code}
import io, unittest
class Example(unittest.TestCase):
{checks}

report = io.StringIO()
result = unittest.TextTestRunner(stream=report, verbosity=2).run(
    unittest.defaultTestLoader.loadTestsFromTestCase(Example))
print(report.getvalue().splitlines()[0])
for _, trace in result.failures + result.errors:
    print(trace.strip().splitlines()[-1])
raise SystemExit(0 if result.wasSuccessful() else 1)
PY
"""


def paired(case, start, history, source, output, detail, root):
    """Use the separate-receipt control for both. All tool calls match byte for byte."""
    raw = request_pair(case, start, history, source, output, root)["separate"]
    annotated = deepcopy(raw)
    receipt = annotated["messages"][-2]
    require(receipt["tool_call_id"] == "call_public3", "wrong example")
    name = "delete_queries" if case == "code-11" else "message_metadata"
    title = f"test_{name} (__main__.Example) ... "
    mismatch = "2 != 1" if case == "code-11" else "2 != 3"
    expected = "ok\n" if start == "complete" else f"FAIL\nAssertionError: {mismatch}\n"
    require(detail == title + expected, "unexpected unittest output")
    receipt["content"] += detail
    return dict(raw=raw, assertion=annotated)


def project(body, pair, arm):
    """Verify the full real CLI history before projecting only the initial demo result."""
    require(arm in ARMS, "unknown view")
    raw, full = (pair[key] for key in ARMS)
    verified = continuation(body, full)
    prefix = deepcopy(full)
    require(prefix["messages"][-2]["content"].startswith(raw["messages"][-2]["content"]), "different log")
    prefix["messages"][-2]["content"] = raw["messages"][-2]["content"]
    require(encode(prefix) == encode(raw), "different history")
    if arm == "raw":
        verified["messages"] = raw["messages"] + verified["messages"][len(raw["messages"]):]
    return verified
