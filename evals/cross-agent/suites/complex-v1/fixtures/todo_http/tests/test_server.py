import json
import re
import subprocess
import sys
import tempfile
import time
import unittest
import urllib.error
import urllib.request
from pathlib import Path


class ServerCase(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.data = Path(self.tmp.name) / "todos.json"
        self.proc = None
        self.start()

    def start(self):
        self.proc = subprocess.Popen(
            [sys.executable, "server.py", "--port", "0", "--data", str(self.data)],
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
            cwd=str(Path(__file__).resolve().parent.parent),
        )
        deadline = time.time() + 10
        port = None
        while time.time() < deadline:
            line = self.proc.stdout.readline()
            if not line:
                break
            m = re.fullmatch(r"PORT=(\d+)\s*", line)
            if m:
                port = int(m.group(1))
                break
        if port is None:
            self.fail("server did not print PORT=<n>")
        self.base = f"http://127.0.0.1:{port}"

    def stop(self):
        if self.proc is not None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.proc.kill()
            self.proc = None

    def tearDown(self):
        self.stop()
        self.tmp.cleanup()

    def req(self, method, path, body=None, raw=None):
        data = raw if raw is not None else (json.dumps(body).encode() if body is not None else None)
        req = urllib.request.Request(self.base + path, data=data, method=method)
        if data is not None:
            req.add_header("Content-Type", "application/json")
        try:
            with urllib.request.urlopen(req, timeout=5) as resp:
                raw_body = resp.read().decode()
                return resp.status, (json.loads(raw_body) if raw_body else None)
        except urllib.error.HTTPError as err:
            raw_body = err.read().decode()
            return err.code, (json.loads(raw_body) if raw_body else None)

    def test_health_create_list(self):
        self.assertEqual(self.req("GET", "/health"), (200, {"status": "ok"}))
        status, todo = self.req("POST", "/todos", {"title": "  Buy milk  ", "tags": ["home", " errand ", "home"]})
        self.assertEqual(status, 201)
        self.assertEqual(todo, {"id": 1, "title": "Buy milk", "tags": ["home", "errand"], "done": False})
        status, todos = self.req("GET", "/todos")
        self.assertEqual(status, 200)
        self.assertEqual(todos, [todo])

    def test_patch_delete_filter(self):
        a = self.req("POST", "/todos", {"title": "A"})[1]
        b = self.req("POST", "/todos", {"title": "B"})[1]
        status, updated = self.req("PATCH", f"/todos/{a['id']}", {"done": True, "tags": ["x"]})
        self.assertEqual(status, 200)
        self.assertEqual(updated, {"id": 1, "title": "A", "tags": ["x"], "done": True})
        status, done = self.req("GET", "/todos?done=true")
        self.assertEqual(status, 200)
        self.assertEqual(done, [updated])
        status, pending = self.req("GET", "/todos?done=false")
        self.assertEqual(pending, [b])
        status, _ = self.req("DELETE", f"/todos/{a['id']}")
        self.assertEqual(status, 204)
        self.assertEqual(self.req("GET", f"/todos/{a['id']}")[0], 404)

    def test_persistence_restart(self):
        t = self.req("POST", "/todos", {"title": "persist"})[1]
        self.req("DELETE", "/todos/999")  # no-op 404
        self.stop()
        self.start()
        self.assertEqual(self.req("GET", "/todos")[1], [t])
        t2 = self.req("POST", "/todos", {"title": "next"})[1]
        self.assertEqual(t2["id"], 2)

    def test_validation(self):
        for body in ({"title": ""}, {"title": "x" * 101}, {"title": "x", "tags": ["ok", ""]},
                     {"title": "x", "tags": "nope"}, {"title": "x", "extra": 1}, {"no_title": 1}):
            self.assertEqual(self.req("POST", "/todos", body)[0], 400, body)
        status, todo = self.req("POST", "/todos", {"title": "ok"})
        status, _ = self.req("PATCH", f"/todos/{todo['id']}", {"title": "", "done": True})
        self.assertEqual(status, 400)
        self.assertEqual(self.req("GET", f"/todos/{todo['id']}")[1]["done"], False)
        self.assertEqual(self.req("PUT", "/todos", {"title": "x"})[0], 405)
        self.assertEqual(self.req("GET", "/nope")[0], 404)


if __name__ == "__main__":
    unittest.main()
