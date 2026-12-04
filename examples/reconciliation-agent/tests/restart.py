"""Restart the actual host on each graph boundary and inspect the receiver and model ledger."""
import json
import sqlite3
import subprocess
import sys
import tempfile
from pathlib import Path

binary = sys.argv[1]
for mode in ("workflow", "hybrid", "autonomous"):
    for different in (False, True):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            expected, actual = home / "expected.json", home / "actual.json"
            expected.write_text('{"A":100}')
            actual.write_text(json.dumps({"A": 101 if different else 100}))

            def command(action, *args):
                result = subprocess.run([binary, home, action, "run", *args], capture_output=True, text=True, check=True)
                return json.loads(result.stdout) if result.stdout.strip() else None

            def step():
                return command("step", mode, expected, actual)

            command("admit", mode, expected, actual)
            for boundary in range(12):
                result = step()
                if result["status"] == "awaiting_approval":
                    assert not (home / "review.json").exists()
                    assert step() == result
                    req = result["request"]
                    command("approve", str(req["revision"]), req["fingerprint"])
                elif result["status"] == "completed":
                    break
                else:
                    assert result["status"] == "advanced", result
            else:
                raise AssertionError("graph did not terminate")
            report = home / "review.json"
            identity = (report.stat().st_ino, report.stat().st_mtime_ns, report.read_bytes())
            assert step() == result
            assert (report.stat().st_ino, report.stat().st_mtime_ns, report.read_bytes()) == identity
            with sqlite3.connect(home / "state.db") as db:
                calls, = db.execute("SELECT count(*) FROM model_requests WHERE run_id='run'").fetchone()
                writes, = db.execute("SELECT count(*) FROM tool_operations WHERE run_id='run' AND tool='publish_review'").fetchone()
            assert calls == int(different and mode != "workflow"), (mode, different, calls)
            assert writes == 1
            print(mode, "difference" if different else "equal", "model_requests", calls, "writes", writes)

with tempfile.TemporaryDirectory() as tmp:
    home = Path(tmp)
    source = home / "ledger.json"
    source.write_text('{"A":100}')
    subprocess.run([binary, home, "admit", "pinned", "workflow", source, source], check=True)
    profile = Path(__file__).resolve().parents[3] / "profiles/reconciliation.toml"
    override = home / "profiles/reconciliation.toml"
    override.parent.mkdir(exist_ok=True)
    override.write_text(profile.read_text().replace('version = "1"', 'version = "2"'))
    result = subprocess.run([binary, home, "step", "pinned", "workflow", source, source], capture_output=True, text=True)
    assert result.returncode and "Run binding changed" in result.stderr, result.stderr
    assert not (home / "review.json").exists()
    print("changed profile refused before receiver dispatch")
