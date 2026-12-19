"""Public inputs for offline calibration. Do not include grader results in model requests."""

from experiment import AFTER
from nodes import NODES


def reproduction(case):
    """The visible behavior, obtained independently for each implementation."""
    if case not in ("code-11", "code-06"):
        raise ValueError("expected a pre-edit case")
    body = NODES[case].commands[-1].split("\n", 1)[1].removesuffix("\nPY")
    if case == "code-06":
        return body.replace(
            "print(message.locations, message.uuids)",
            'print("locations", list(message.locations), "uuids", list(message.uuids))',
        )
    return (
        body
        + """
from django.db.models.signals import pre_delete
seen=[]
def listener(sender,instance,**kwargs):
    seen.append((sorted(instance.get_deferred_fields()),instance.note))
pre_delete.connect(listener,sender=Item)
p=Parent.objects.create()
Item.objects.create(parent=p,note='event')
reset_queries()
p.delete()
print("pre_delete(sender=Item): (deferred_fields,note)", seen, "SELECTs",sum(q['sql'].startswith('SELECT') for q in connection.queries))
"""
    )


def sample_files(case, arm):
    """Contents of the sibling examples directory in a fresh isolated copy."""
    if arm not in AFTER or case not in ("code-12", "code-17"):
        raise ValueError("expected a post-edit case and condition")
    if case == "code-12":
        test = """import unittest
from demo_data import payload
from django.conf import settings
settings.configure(DEFAULT_CHARSET='utf-8')
from django.http import HttpResponse
class Example(unittest.TestCase):
    def test_body(self):
        self.assertEqual(HttpResponse(payload).content, payload.tobytes())
"""
        data = "payload = memoryview(b'abcdef')" + ("[2:5]" if arm == "failure" else "")
    else:
        test = """import unittest, warnings
from demo_data import cols
with warnings.catch_warnings(record=True) as notices:
    from sympy import Matrix
class Example(unittest.TestCase):
    def test_insert(self):
        grid = Matrix([[1,2,3], [4,5,6]])
        block = Matrix([[7]*cols, [8]*cols])
        self.assertEqual(grid.col_insert(1,block).tolist(), [[1]+[7]*cols+[2,3], [4]+[8]*cols+[5,6]])
"""
        data = "cols = " + ("1" if arm == "failure" else "2")
    files = {"test_sample.py": test}
    if arm != "startup":
        files["demo_data.py"] = data + "\n"
    return files
