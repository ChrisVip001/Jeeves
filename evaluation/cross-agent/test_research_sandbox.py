"""Smoke test the same profile used to launch research agents."""

import os
import socket
import sys
import subprocess
import tempfile
import unittest
from pathlib import Path

from research_sandbox import ResearchSandbox


@unittest.skipUnless(sys.platform == "darwin", "requires macOS")
class ResearchSandboxTest(unittest.TestCase):
    def test_packet_visible_and_other_files_and_endpoint_denied(self):
        with tempfile.TemporaryDirectory(dir="/private/tmp") as directory, socket.socket() as proxy, socket.socket() as other:
            root = Path(directory)
            scratch = root / "scratch"
            scratch.mkdir()
            (scratch / "approved").write_text("approved")
            sentinel = root / "outside"
            sentinel.write_text("outside")
            (scratch / "link").symlink_to(sentinel)
            for sock in (proxy, other):
                sock.bind(("127.0.0.1", 0))
                sock.listen()
            port = proxy.getsockname()[1]
            wrong_port = other.getsockname()[1]
            profile = ResearchSandbox(scratch, f"http://127.0.0.1:{port}", [])
            process = subprocess.run(
                profile.wrap([
                    "/bin/sh", "-c",
                    '/bin/cat approved && ! /bin/cat "$1" && ! /bin/cat link && '
                    '! /bin/ls .. && ! /bin/ln "$1" hardlink && '
                    '/usr/bin/nc -z -w 1 127.0.0.1 "$2" && '
                    '! /usr/bin/nc -z -w 1 127.0.0.1 "$3"',
                    "probe", str(sentinel), str(port), str(wrong_port),
                ], os.environ), cwd=scratch, capture_output=True, text=True, timeout=10,
            )
            self.assertEqual(process.returncode, 0, process.stderr)
            self.assertEqual(process.stdout, "approved")
            self.assertFalse((scratch / "hardlink").exists())


if __name__ == "__main__":
    unittest.main()
