"""Owner-side acceptance verdicts for stable workspace snapshots, hidden from the model."""
from __future__ import annotations

import hashlib
import json
import os
import shutil
import socket
import stat
import subprocess
import tempfile
import threading
import time
from pathlib import Path

from research_sandbox import ResearchSandbox


def fingerprint(root: Path) -> bytes:
    digest = hashlib.sha256()
    for path in sorted(root.rglob("*")):
        mode = path.lstat().st_mode
        digest.update(os.fsencode(path.relative_to(root)) + b"\0")
        if stat.S_ISLNK(mode):
            digest.update(b"L" + os.fsencode(path.readlink()) + b"\0")
        elif stat.S_ISREG(mode):
            size = path.stat().st_size
            digest.update(f"F{size}:".encode())
            with path.open("rb") as source:
                for data in iter(lambda: source.read(65536), b""):
                    digest.update(data)
        elif stat.S_ISDIR(mode):
            digest.update(b"D")
        else:
            raise ValueError("Unsupported workspace entry")
    return digest.digest()


class AcceptanceProbe:
    def __init__(self, work: Path, script: Path, log: Path):
        self.work = work.resolve()
        self.script = script.read_bytes()
        self.log = log
        self.last_revision = fingerprint(self.work)
        self.last_passed = False
        self.directory = tempfile.TemporaryDirectory(prefix="xa-check-", dir="/private/tmp")
        self.path = Path(self.directory.name) / "check.sock"
        self.listener = socket.socket(socket.AF_UNIX)
        self.listener.bind(str(self.path))
        self.listener.listen(1)
        self.listener.settimeout(2)
        self.thread = threading.Thread(target=self.serve, daemon=True)
        self.closed = threading.Event()

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_):
        self.closed.set()
        self.listener.close()
        self.thread.join(timeout=17)
        self.directory.cleanup()

    def serve(self) -> None:
        while not self.closed.is_set():
            try:
                connection, _ = self.listener.accept()
                break
            except socket.timeout:
                continue
            except OSError:
                return
        else:
            return
        self.listener.close()
        self.path.unlink(missing_ok=True)
        with connection, connection.makefile("rb") as requests:
            for line in iter(lambda: requests.readline(8192), b""):
                if not line.endswith(b"\n"):
                    return
                try:
                    passed = Path(json.loads(line)).resolve() == self.work and self.check_revision()
                    connection.sendall(b"1\n" if passed else b"0\n")
                except (TypeError, ValueError, OSError):
                    return

    def check_revision(self) -> bool:
        revision = fingerprint(self.work)
        if revision == self.last_revision:
            return self.last_passed
        self.last_revision = revision
        self.last_passed = False
        start = time.monotonic()
        returncode = None
        try:
            with tempfile.TemporaryDirectory(prefix="workspace-", dir=self.directory.name) as directory:
                root = Path(directory)
                snapshot = root / "work"
                shutil.copytree(self.work, snapshot, symlinks=True)
                if fingerprint(snapshot) != revision:
                    return False
                developer_tools = Path("/Library/Developer/CommandLineTools")
                tools = [developer_tools] if developer_tools.is_dir() else []
                sandbox = ResearchSandbox(root, None, tools)
                path = ":".join([*(str(tool / "usr/bin") for tool in tools), "/usr/bin:/bin:/usr/sbin:/sbin"])
                env = {"HOME": str(sandbox.home), "TMPDIR": str(sandbox.tmp),
                       "PATH": path, "PYTHONDONTWRITEBYTECODE": "1"}
                result = subprocess.run(sandbox.wrap(["/bin/bash", "-s"], env),
                                        input=self.script, cwd=snapshot, env=env,
                                        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=15)
                returncode = result.returncode
                self.last_passed = returncode == 0 and fingerprint(self.work) == revision
                return self.last_passed
        except (OSError, ValueError, subprocess.TimeoutExpired):
            return False
        finally:
            with self.log.open("a") as output:
                output.write(json.dumps({"passed": self.last_passed, "returncode": returncode,
                                         "seconds": round(time.monotonic() - start, 3)}) + "\n")
