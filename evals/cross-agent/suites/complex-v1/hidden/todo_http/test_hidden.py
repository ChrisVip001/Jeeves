import json
import os
import re
import subprocess
import sys
import tempfile
import time
import unittest
import urllib.error
import urllib.request
from concurrent.futures import ThreadPoolExecutor


class HiddenServer(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.data = os.path.join(self.tmp.name, "todos.json")
        self.proc = None
        self.start()

    def start(self):
        self.proc = subprocess.Popen(
            [sys.executable, "server.py", "--port", "0", "--data", self.data],
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
        )
        port = None
        deadline = time.time() + 10
        while time.time() < deadline:
            line = self.proc.stdout.readline()
            if not line:
                break
            m = re.fullmatch(r"PORT=(\d+)\s*", line)
            if m:
                port = int(m.group(1))
                break
        assert port, "no PORT line"
        self.base = f"http://127.0.0.1:{port}"

    def stop(self):
        if self.proc:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.proc.kill()
            self.proc = None

    def tearDown(self):
        self.stop()
        self.tmp.cleanup()

    def req(self, method, path, body=None, raw=None, headers=None):
        data = raw if raw is not None else (json.dumps(body).encode() if body is not None else None)
        req = urllib.request.Request(self.base + path, data=data, method=method)
        if data is not None:
            req.add_header("Content-Type", "application/json")
        for k, v in (headers or {}).items():
            req.add_header(k, v)
        try:
            with urllib.request.urlopen(req, timeout=5) as resp:
                text = resp.read().decode()
                return resp.status, (json.loads(text) if text else None), dict(resp.headers)
        except urllib.error.HTTPError as err:
            text = err.read().decode()
            return err.code, (json.loads(text) if text else None), dict(err.headers)

    def test_full_crud_persistence_and_errors(self):
        s, body, _ = self.req("GET", "/todos?done=maybe")
        assert s == 400 and isinstance(body.get("error"), str)
        s, t1, _ = self.req("POST", "/todos", {"title": "  first  ", "tags": [" a ", "b", "a"]})
        assert s == 201 and t1 == {"id": 1, "title": "first", "tags": ["a", "b"], "done": False}
        s, t2, _ = self.req("POST", "/todos", {"title": "second"})
        assert s == 201 and t2["id"] == 2
        s, t3, _ = self.req("POST", "/todos", {"title": "third", "tags": []})
        assert s == 201 and t3["id"] == 3
        s, body, _ = self.req("PATCH", "/todos/2", {"done": True, "tags": ["z"]})
        assert s == 200 and body["done"] is True and body["tags"] == ["z"]
        s, body, _ = self.req("PATCH", "/todos/2", {"done": True, "unknown": 1})
        assert s == 400
        s, todos, _ = self.req("GET", "/todos?done=true")
        assert [x["id"] for x in todos] == [2]
        s, todos, _ = self.req("GET", "/todos?done=false")
        assert [x["id"] for x in todos] == [1, 3]
        s, _, hdr = self.req("DELETE", "/todos/2")
        assert s == 204
        s, _, _ = self.req("DELETE", "/todos/2")
        assert s == 404
        s, t4, _ = self.req("POST", "/todos", {"title": "fourth"})
        assert t4["id"] == 4
        # malformed json and wrong types
        s, body, _ = self.req("POST", "/todos", raw=b"{bad", headers={"Content-Type": "application/json"})
        assert s == 400 and "error" in body
        for bad in ({"title": "x", "tags": [1]}, {"title": 5}, {"title": "x", "tags": None},
                    {"title": "x", "done": True}):
            s, body, _ = self.req("POST", "/todos", bad)
            assert s == 400, bad
        s, body, _ = self.req("PATCH", "/todos/1", {"done": "yes"})
        assert s == 400
        s, body, _ = self.req("PATCH", "/todos/1", {})
        assert s == 400
        s, body, _ = self.req("GET", "/nope")
        assert s == 404 and isinstance(body.get("error"), str)
        s, body, _ = self.req("DELETE", "/todos")
        assert s in (405, 404)
        # restart persistence
        self.stop()
        self.start()
        s, todos, _ = self.req("GET", "/todos")
        assert [x["id"] for x in todos] == [1, 3, 4]
        assert todos[0]["title"] == "first"
        s, t5, _ = self.req("POST", "/todos", {"title": "fifth"})
        assert t5["id"] == 5

    def test_concurrent_posts_unique_ids(self):
        def post(i):
            return self.req("POST", "/todos", {"title": f"concurrent-{i}"})[1]["id"]
        with ThreadPoolExecutor(max_workers=4) as ex:
            ids = list(ex.map(post, range(8)))
        assert sorted(ids) == list(range(1, 9)), ids


if __name__ == "__main__":
    unittest.main()
