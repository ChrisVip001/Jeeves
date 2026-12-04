"""Exercise the shipped Engine in separate OS processes with an independent receiver observer."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
from contextlib import contextmanager, closing
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


sys.path.insert(0, str(Path(__file__).resolve().parents[4] / "scripts"))
from fixture_profile import write_profile

BODY = "库存 17 件\nétagère B\n"
RESULT = "货架 B 的库存为 17 件。"


def framed(*parts):
    h = hashlib.sha256()
    for part in parts:
        data = part.encode()
        h.update(len(data).to_bytes(8, "big"))
        h.update(data)
    return h.hexdigest()


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.server.requests.append(req)
        if self.server.reject_parameter:
            self.send_response(400)
            self.end_headers()
            self.wfile.write(b"unsupported max_completion_tokens")
            return
        if self.server.hold == len(self.server.requests):
            self.server.arrived.set()
            self.server.release.wait(10)
        tools = [m for m in req["messages"] if m["role"] == "tool"]
        if tools:
            assert tools[-1]["content"] == BODY and tools[-1]["tool_call_id"] == "observe"
            assert req["messages"][-2]["tool_calls"][0]["id"] == "observe"
            name, args, call = "propose_delivery", {"body": RESULT}, "draft"
        else:
            assert BODY not in json.dumps(req, ensure_ascii=False)
            name, args, call = "read_source", {}, "observe"
        if self.server.invalid:
            name, args = "propose_delivery", {"body": "unobserved", "destination": "elsewhere"}
        response = {"choices": [{"finish_reason": "tool_calls", "message": {
            "role": "assistant", "tool_calls": [{"id": call, "type": "function",
            "function": {"name": name, "arguments": json.dumps(args, ensure_ascii=False)}}]}}],
            "usage": {"prompt_tokens": 21, "completion_tokens": 7}}
        payload = json.dumps(response).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        try:
            self.wfile.write(payload)
        except (BrokenPipeError, ConnectionResetError):
            pass


class Case:
    def __init__(self, binary, home, mode, server):
        self.binary = binary
        self.home = home
        self.mode = mode
        self.server = server
        self.settings = {}
        self.root = home / "engine"
        self.source = home / "input.txt"
        self.source.write_text(BODY)
        self.profile = home / "models.json"
        if mode == "react":
            self.profile.write_text(json.dumps({"profiles": [{"id": "local", "provider": "ollama",
                "model": "fixture", "base_url": f"http://127.0.0.1:{server.server_port}/v1"}]}))
        else:
            self.profile.write_text("broken model config is irrelevant to copy")

    def spawn(self, *args):
        write_profile(self.home, **self.settings)
        return subprocess.Popen([self.binary, *map(str, args)], env={**os.environ, "JEEVES_HOME": str(self.home)},
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)

    def cmd(self, *args, error=None, raw=False):
        p = self.spawn(*args)
        out, err = p.communicate(timeout=15)
        if error:
            assert p.returncode != 0 and error in err, (args, err, out)
            return
        assert p.returncode == 0, (args, err, out)
        return out if raw else json.loads(out)

    def start(self, key="R"):
        options = ["local", "用一句中文说明库存"] if self.mode == "react" else []
        return self.cmd("start", key, self.mode, self.source, "inventory", *options)

    def proposal(self):
        run = self.cmd("drive", "R")
        assert run["phase"] == "AwaitingApproval"
        op = run["operation"]
        assert op["id"] == framed("document-v1", run["executionId"], "delivery", "0")
        assert op["body"] == (RESULT if self.mode == "react" else BODY)
        assert run["approvalDigest"] == framed("deliver-v1", op["id"], op["inbox"], "inventory", op["body"])
        return run

    def review(self, run, decision="approve"):
        return self.cmd(decision, "R", run["revision"], run["approvalDigest"])

    def query(self, name, sql, args=()):
        with closing(sqlite3.connect(self.root / name)) as db:
            return db.execute(sql, args).fetchall()

    def track(self):
        with closing(sqlite3.connect(self.root / "inbox.sqlite")) as db:
            db.executescript("CREATE TABLE publish_attempts(operation TEXT); CREATE TRIGGER count_sends "
                             "BEFORE INSERT ON documents BEGIN INSERT INTO publish_attempts VALUES(new.operation); END;")

    def effects(self):
        return self.query("inbox.sqlite", "SELECT count(*) FROM publish_attempts")[0][0]

    def phase(self):
        return json.loads(self.query("state.db", "SELECT checkpoint FROM document_checkpoints WHERE id='R'")[0][0])["phase"]

    def verified(self, attempts):
        first = self.cmd("drive", "R")
        receipt = first["phase"]["Delivered"]
        op = first["operation"]
        assert receipt["operation"] == op["id"] and receipt["digest"] == first["approvalDigest"]
        assert self.query("inbox.sqlite", "SELECT receipt, destination, body FROM documents") == [
            (receipt["id"], op["destination"], op["body"])]
        assert self.cmd("drive", "R") == first
        assert self.cmd("read", "R", raw=True) == op["body"]
        assert self.effects() == 1
        assert len(self.server.requests) == attempts == len(first["modelAttempts"])
        assert not (self.home / "state.db").exists()
        return first


def until(check, child):
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        if check():
            return
        assert child.poll() is None, child.communicate()
        time.sleep(.01)
    raise AssertionError("process failed to reach durable boundary")


@contextmanager
def running(p):
    try:
        yield p
    finally:
        p.kill()
        p.communicate(timeout=5)


def crash(c, accepted):
    initial = c.start()
    assert c.start() == initial
    c.track()
    c.source.write_text("changed after admission")
    opts = ["local", "用一句中文说明库存"] if c.mode == "react" else []
    c.cmd("start", "R", c.mode, c.source, "inventory", *opts, error="different assignment")
    preview = c.proposal()
    c.review(preview)
    with closing(sqlite3.connect(c.root / "inbox.sqlite")) as receiver, closing(sqlite3.connect(c.root / "state.db")) as journal:
        receiver.execute("BEGIN IMMEDIATE")
        with running(c.spawn("drive", "R")) as child:
            until(lambda: c.phase() == "Dispatched", child)
            c.cmd("drive", "R", error="another command owns")
            if accepted:
                journal.execute("BEGIN IMMEDIATE")
                receiver.rollback()
                until(lambda: c.effects() == 1, child)
        journal.rollback()
        receiver.rollback()
    assert c.phase() == "Dispatched"
    if not accepted:
        assert c.effects() == 0
        fresh = c.cmd("drive", "R")
        assert fresh["phase"] == "AwaitingApproval" and fresh["operation"] == preview["operation"]
        c.cmd("approve", "R", preview["revision"], preview["approvalDigest"], error="stale review")
        c.review(fresh)
    else:
        # A BEFORE INSERT trigger counts even idempotent re-submissions.
        assert c.effects() == 1
    final = c.verified(2 if c.mode == "react" else 0)
    assert all(a["usage"] == {"input_tokens": 21, "output_tokens": 7} for a in final["modelAttempts"])


def review(c):
    c.start()
    c.start("other")
    c.track()
    preview = c.proposal()
    other = c.cmd("drive", "other")
    c.cmd("approve", "R", preview["revision"], other["approvalDigest"], error="stale review")
    c.cmd("approve", "R", preview["revision"] + 1, preview["approvalDigest"], error="stale review")
    approved = c.review(preview)
    assert c.review(approved, "deny")["phase"] == "Denied"
    assert c.cmd("drive", "R")["phase"] == "Denied"
    c.cmd("deny", "other", other["revision"], other["approvalDigest"])
    assert c.cmd("drive", "other")["phase"] == "Denied"
    assert c.effects() == 0


def interrupted_model(c, round_number=1):
    c.start()
    c.track()
    c.server.hold = round_number
    with running(c.spawn("drive", "R")) as child:
        assert c.server.arrived.wait(5)
        assert c.phase() == "ModelPending"
        p = c.cmd("status", "R")
        c.cmd("retry-model", "R", p["revision"], error="another command owns")
    c.server.hold = False
    c.server.release.set()
    for _ in range(2):
        assert c.cmd("drive", "R")["modelAttempts"][-1] == {"decision": round_number, "usage": None}
    assert len(c.server.requests) == round_number and c.effects() == 0
    c.cmd("retry-model", "R", p["revision"])
    c.review(c.proposal())
    attempts = c.verified(3)["modelAttempts"]
    assert attempts[round_number - 1]["usage"] is None
    assert [a["decision"] for a in attempts] == ([1, 1, 2] if round_number == 1 else [1, 2, 2])


def bad_model(c):
    c.start()
    c.track()
    original = c.profile.read_text()
    c.profile.write_text(original.replace('"fixture"', '"other"'))
    c.cmd("drive", "R", error="route changed")
    assert len(c.server.requests) == 0
    c.profile.write_text(original)
    c.server.invalid = True
    c.cmd("drive", "R", error="unsupported action")
    pending = c.cmd("drive", "R")
    assert pending["phase"] == "ModelPending" and len(c.server.requests) == 1
    assert pending["modelAttempts"][0]["usage"]["output_tokens"] == 7
    assert c.effects() == 0


def single_attempt(c):
    c.start()
    c.track()
    c.server.reject_parameter = True
    c.cmd("drive", "R", error="400")
    assert len(c.server.requests) == 1, f"one reservation sent {len(c.server.requests)} HTTP requests"
    assert c.cmd("drive", "R")["phase"] == "ModelPending" and c.effects() == 0


def expired(c):
    c.start()
    c.track()
    c.settings["approval_timeout_secs"] = 5
    original = c.proposal()
    grant = c.review(original)["reviews"][-1]
    with closing(sqlite3.connect(c.root / "state.db")) as journal:
        journal.execute("BEGIN IMMEDIATE")
        time.sleep(max(0, grant["valid_until"] - time.time() - 2))
        with running(c.spawn("drive", "R")) as child:
            time.sleep(max(0, grant["valid_until"] - time.time()) + .1)
            journal.rollback()
            out, err = child.communicate(timeout=8)
            assert child.returncode == 0, err
            fresh = json.loads(out)
    assert fresh["phase"] == "AwaitingApproval" and c.effects() == 0
    c.cmd("approve", "R", original["revision"], original["approvalDigest"], error="stale review")
    del c.settings["approval_timeout_secs"]
    c.review(fresh)
    assert len(c.verified(0)["reviews"]) == 2


def checkpoint_format(c):
    c.start()
    c.track()
    with closing(sqlite3.connect(c.root / "state.db")) as db:
        db.execute("UPDATE document_checkpoints SET checkpoint=json_set(checkpoint,'$.workflow','workflow-v99')")
        db.commit()
    c.cmd("drive", "R", error="workflow-v99")
    assert c.effects() == 0 and len(c.server.requests) == 0 and c.phase() == "Ready"
    with closing(sqlite3.connect(c.root / "state.db")) as db:
        db.execute("UPDATE document_checkpoints SET checkpoint=json_remove(checkpoint,'$.workflow')")
        db.commit()
    c.review(c.proposal())
    assert c.query("state.db", "SELECT json_extract(checkpoint,'$.workflow') FROM document_checkpoints") == [("document-v1",)]
    c.verified(2 if c.mode == "react" else 0)


def evidence(c):
    c.start()
    c.track()
    c.review(c.proposal())
    with closing(sqlite3.connect(c.root / "state.db")) as db:
        db.executescript("CREATE TRIGGER fail_settle BEFORE UPDATE ON document_checkpoints "
                         "WHEN json_type(new.checkpoint,'$.phase.Delivered') IS NOT NULL "
                         "BEGIN SELECT RAISE(ABORT,'fault at settlement'); END;")
    c.cmd("drive", "R", error="fault at settlement")
    assert c.effects() == 1 and c.phase() == "Dispatched"
    with closing(sqlite3.connect(c.root / "inbox.sqlite")) as db:
        db.execute("UPDATE documents SET body='different'")
        db.commit()
    c.cmd("drive", "R", error="receiver evidence mismatched")
    assert c.phase() == "Dispatched" and c.effects() == 1
    c.cmd("read", "R", error="no confirmed delivery")
    (c.root / "inbox.sqlite").rename(c.root / "original.sqlite")
    c.cmd("drive", "R", error="opening local receiver")
    c.start("new")
    c.cmd("drive", "R", error="different receiver identity")


def build_variant(directory, minimal):
    args = ["cargo", "build", "--locked", "-p", "jeeves-engine-local", "--message-format=json"]
    if minimal:
        args.append("--no-default-features")
    output = subprocess.check_output(args, text=True)
    [exe] = [item["executable"] for line in output.splitlines()
             if (item := json.loads(line)).get("executable") and item["target"]["kind"] == ["bin"]]
    target = directory / (("minimal-" if minimal else "full-") + Path(exe).name)
    shutil.copy2(exe, target)
    return target


def switch_builds(root, server):
    minimal = build_variant(root, minimal=True)
    full = build_variant(root, minimal=False)
    for mode in ("copy", "react"):
        home = root / mode
        home.mkdir()
        case = Case(full, home, mode, server)
        admitted = case.start()
        case.track()
        case.binary = minimal
        assert case.cmd("status", "R") == admitted
        if mode == "react":
            case.cmd("start", "new", "react", case.source, "dst", "local", "goal", error="requires the react feature")
            case.cmd("general", "start", error="requires the react feature")
            case.cmd("drive", "R", error="requires the react feature")
            case.cmd("retry-model", "R", admitted["revision"], error="requires the react feature")
            assert case.cmd("status", "R") == admitted and not server.requests
            assert not (case.root / "general").exists()
            assert case.query("state.db", "SELECT id FROM document_checkpoints") == [("R",)]
            case.binary = full
        proposal = case.proposal()
        case.binary = minimal
        if mode == "react":
            case.cmd("approve", "R", proposal["revision"], proposal["approvalDigest"], error="requires the react feature")
            assert case.cmd("status", "R") == proposal
            case.binary = full
            approved = case.review(proposal)
            case.binary = minimal
            case.cmd("drive", "R", error="requires the react feature")
            assert case.effects() == 0
            assert case.review(approved, "deny")["phase"] == "Denied"
            case.binary = full
            assert case.cmd("drive", "R")["phase"] == "Denied"
            assert case.effects() == 0 and len(server.requests) == 2
        else:
            settings = home / "settings.json"
            settings.write_text('{"writeEnabled": "bad"}')
            case.cmd("approve", "R", proposal["revision"], proposal["approvalDigest"], error="invalid JSON data")
            assert case.cmd("status", "R") == proposal and case.effects() == 0
            settings.write_text("{}")
            case.review(proposal)
            case.binary = full
            delivered = case.verified(0)
            case.binary = minimal
            assert case.verified(0) == delivered
    print("PASS two builds, shared copy receipt, unsupported model execution held, revocation honored")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as home, ThreadingHTTPServer(("127.0.0.1", 0), Provider) as server:
        server.requests, server.hold, server.invalid, server.reject_parameter = [], False, False, False
        server.arrived, server.release = threading.Event(), threading.Event()
        threading.Thread(target=server.serve_forever, daemon=True).start()
        if sys.argv[1:] == ["--builds"]:
            switch_builds(Path(home), server)
            sys.exit(0)
        binary, scenario, mode = sys.argv[1:]
        c = Case(binary, Path(home), mode, server)
        if scenario.startswith("crash-"):
            crash(c, accepted=scenario == "crash-after")
        else:
            {"review": review, "model": interrupted_model, "model-after-read": lambda c: interrupted_model(c, 2), "bad-model": bad_model, "evidence": evidence,
             "checkpoint-format": checkpoint_format, "single-attempt": single_attempt, "expired": expired}[scenario](c)
        print(f"{mode} {scenario}: PASS, loopback HTTP requests={len(server.requests)}")
