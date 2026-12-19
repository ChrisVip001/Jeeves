"""No real project, network access, or provider needed."""

import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest

from checkout import LAUNCHERS, bind_checkout


class Checkout(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory(prefix="study pack ")
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.work = self.root / "sandbox/work"
        self.bin = self.root / "tools/bin"
        self.bin.mkdir(parents=True)
        (self.work / "tests/subdir").mkdir(parents=True)
        (self.work / "src").mkdir()
        (self.work / "project.py").write_text("value = 1\n")
        (self.work / "src/component.py").write_text("value = 2\n")
        # Stand-ins for the four launchers in the disposable public pack.
        for name in LAUNCHERS:
            wrapper = self.bin / name
            wrapper.write_text('''#!/bin/bash
set -eu
root=$(cd "$(dirname "$0")/.." && pwd -P)
work="$PWD"
export PYTHONPATH="$work:$work/src:$root/lib"
exec "$INTERPRETER" -BS "$@"
''')
            wrapper.chmod(0o700)

    def test_root_and_src_imports_survive_cd_without_changing_the_process_directory(self):
        bind_checkout(self.root)
        for name in LAUNCHERS:
            cwd = self.work / "tests/subdir"
            command = "import project, component, os; print(project.value + component.value, os.getcwd())"
            result = subprocess.run([self.bin / name, "-c", command], cwd=cwd, text=True,
                                    env=dict(INTERPRETER=sys.executable, PATH=os.defpath), capture_output=True,
                                    check=True, timeout=10)
            self.assertEqual(result.stdout.strip(), f"3 {cwd}")

    def test_bad_last_launcher_does_not_partially_modify_pack(self):
        first = self.bin / LAUNCHERS[0]
        before = first.read_bytes()
        last = self.bin / LAUNCHERS[-1]
        last.rename(self.root / "original")
        last.symlink_to(self.root / "original")
        with self.assertRaisesRegex(ValueError, "independent launcher"):
            bind_checkout(self.root)
        self.assertEqual(first.read_bytes(), before)
