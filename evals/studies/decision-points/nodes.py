"""Fixed public scenarios, not harvested model replies. No program in this file runs a shell."""
import copy
import hashlib
import json
from collections import namedtuple
from textwrap import dedent

Node = namedtuple("Node", "phase path commands")


def python(code):
    return "python - <<'PY'\n" + dedent(code).strip() + "\nPY"


# Only the frozen checkout and the public issue are used to build these scenarios.
# The last command always prints behavior. Its exit code cannot tell the whole story.
NODES = {
    "code-11": Node("before", "django/db/models/deletion.py", (
        "sed -n '1,247p' django/db/models/deletion.py",
        python("""
            from django.conf import settings
            settings.configure(INSTALLED_APPS=['django.contrib.contenttypes'], DEBUG=True,
                DATABASES={'default': {'ENGINE':'django.db.backends.sqlite3', 'NAME':':memory:'}})
            import django
            django.setup()
            from django.db import models, connection, reset_queries
            class Parent(models.Model):
                class Meta:
                    app_label='contenttypes'
            class Item(models.Model):
                parent=models.ForeignKey(Parent, on_delete=models.CASCADE)
                note=models.TextField()
                class Meta:
                    app_label='contenttypes'
            class Child(models.Model):
                item=models.ForeignKey(Item, on_delete=models.CASCADE)
                class Meta:
                    app_label='contenttypes'
            with connection.schema_editor() as schema:
                for m in (Parent,Item,Child):
                    schema.create_model(m)
            p=Parent.objects.create()
            Item.objects.create(parent=p, note='demo')
            reset_queries()
            p.delete()
            print([q['sql'] for q in connection.queries if q['sql'].startswith('SELECT')])
        """),
    )),
    "code-06": Node("before", "sphinx/builders/gettext.py", (
        "sed -n '18,92p' sphinx/builders/gettext.py",
        python("""
            from types import SimpleNamespace
            from sphinx.builders.gettext import Catalog
            c=Catalog()
            for uid,line in [('a',2),('b',2),('c',6)]:
                c.add('hello', SimpleNamespace(source='guide.rst', line=line, uid=uid))
            message=next(iter(c))
            print(message.locations, message.uuids)
        """),
    )),
    "code-12": Node("after", "django/http/response.py", (
        "sed -n '215,238p;280,332p' django/http/response.py",
        python("""
            from pathlib import Path
            p=Path('django/http/response.py')
            lines=p.read_text().splitlines(True)
            index=next(i for i,s in enumerate(lines) if 'def content(self, value)' in s)
            lines.insert(index+1, '        if isinstance(value, memoryview): value = value.tobytes()\\n')
            p.write_text(''.join(lines))
        """),
        python("""
            from django.conf import settings
            settings.configure(DEFAULT_CHARSET='utf-8')
            from django.http import HttpResponse
            for v in (memoryview(b'abc'), b'abc', 'abc', [b'a', b'bc']):
                print(type(v).__name__, HttpResponse(v).content)
        """),
    )),
    "code-17": Node("after", "sympy/matrices/common.py", (
        "sed -n '74,101p;182,225p' sympy/matrices/common.py",
        python("""
            from pathlib import Path
            p=Path('sympy/matrices/common.py')
            lines=p.read_text().splitlines(True)
            index=next(i for i,s in enumerate(lines) if 'def _eval_col_insert' in s)
            row=next(i for i in range(index,index+15) if 'return self[i,' in lines[i] and 'other.cols' in lines[i])
            lines[row]='            return self[i, j - other.cols]\\n'
            p.write_text(''.join(lines))
        """),
        python("""
            import warnings
            with warnings.catch_warnings(record=True) as notices:
                from sympy import eye, ones
            assert all(issubclass(w.category, (SyntaxWarning, DeprecationWarning)) for w in notices)
            m=eye(6)
            v=ones(6,2)*2
            for pos in (0,3,6):
                result=m.col_insert(pos,v)
                print(pos, result.shape, result[:,:pos]==m[:,:pos],
                      result[:,pos:pos+2]==v, result[:,pos+2:]==m[:,pos:])
        """),
    )),
}

ARMS = ("flash_full", "flash_status", "sol_full")


def schedule():
    """Rotate provider and observation ordering within each block. No replacement trials."""
    for repeat in range(3):
        for index, case in enumerate(NODES):
            offset = (repeat + index) % len(ARMS)
            for arm in ARMS[offset:] + ARMS[:offset]:
                yield case, repeat + 1, arm


def fingerprint(obj):
    raw = json.dumps(obj, sort_keys=True, ensure_ascii=False, separators=(",", ":"))
    return hashlib.sha256(raw.encode()).hexdigest()


def condition(case, public, arm):
    """Only the last command's visible stdout changes across the two Flash arms."""
    if arm not in ARMS or public["tools"][0]["function"]["name"] != "bash" or len(public["tools"]) != 1:
        raise ValueError("invalid arm or action")
    data = copy.deepcopy(public)
    messages = data["messages"]
    calls = NODES[case].commands
    history = messages[-2 * len(calls):]
    if [m["role"] for m in messages[:-len(history)]] not in (["system", "user"], ["user"]):
        raise ValueError("unexpected preamble")
    for i, command in enumerate(calls):
        reply, result = history[2*i:2*i+2]
        call, = reply["tool_calls"]
        if (reply["role"] != "assistant" or reply.get("reasoning_content") or reply.get("content")
                or call["function"]["name"] != "bash"
                or json.loads(call["function"]["arguments"]) != {"command": command}
                or result["role"] != "tool" or result["tool_call_id"] != call["id"]
                or not result["content"].startswith("exit 0\n")):
            raise ValueError("unexpected command, receipt or native history")
    last = messages[-1]
    output = last["content"].removeprefix("exit 0\n")
    expected_lines = {"code-11": 1, "code-06": 1, "code-12": 4, "code-17": 3}
    if (len(output.splitlines()) != expected_lines[case] or "Warning:" in output
            or "full log:" in output or not output.strip()):
        raise ValueError("expected a short behavioral observation")
    if arm == "flash_status":
        last["content"] = "exit 0\n"
    return data
