#!/usr/bin/env python3
"""Rehearse the incremental-to-baseline cutover against consistent, private SQLite copies."""
import argparse
import hashlib
import json
import os
import sqlite3
import subprocess
import tempfile
from contextlib import closing
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TABLES = (
    "agent_tasks", "task_artifacts", "task_runs", "task_sources", "task_completions",
    "task_verifications", "approval_log", "interaction_receipts", "desktop_receipts",
    "receipts", "tool_operations", "usage_ledger",
)


def snapshot(source, dest):
    with closing(sqlite3.connect(source.resolve().as_uri() + "?mode=ro", uri=True)) as live:
        with closing(sqlite3.connect(dest)) as copy:
            live.backup(copy)


def quoted(identifier):
    return '"' + identifier.replace('"', '""') + '"'


def fingerprint(db, table, columns):
    digest = hashlib.sha256()
    count = 0
    names = ",".join(map(quoted, columns))
    for row in db.execute(f"SELECT {names} FROM {quoted(table)} ORDER BY {names}"):
        for field in row:
            value = field if isinstance(field, bytes) else repr(field).encode()
            digest.update(type(field).__name__.encode() + b":" + len(value).to_bytes(8, "big") + value)
        count += 1
    return count, digest.digest()


def compare(before, after, old, new):
    columns = [r[1] for r in before.execute(f"PRAGMA table_info({quoted(old)})")]
    assert columns, old
    original = fingerprint(before, old, columns)
    assert original == fingerprint(after, new, columns), f"contents differ in {new}"
    print(f"{new}: {original[0]} rows identical")


def run(state, accounts):
    with tempfile.TemporaryDirectory(prefix="jeeves-cutover-") as directory:
        root = Path(directory)
        bundle, home = root / "bundle", root / "home"
        bundle.mkdir()
        snapshot(state, bundle / "state.db")
        snapshot(accounts, root / "accounts.sqlite")
        env = dict(os.environ, JEEVES_HOME=str(home))
        binary = str(ROOT / "target/debug/jeeves")
        with closing(sqlite3.connect(bundle / "state.db")) as source:
            version = source.execute("SELECT max(version) FROM _sqlx_migrations").fetchone()[0]
            assert version in (24, 25), "requires an incremental v24 or v25 snapshot"
            (bundle / "jeeves-home.json").write_text(json.dumps({"format": 1, "schema": version}))
            subprocess.run([binary, "home", "import", str(bundle)], env=env, check=True)
            backup, = home.glob("state.db.pre-*")
            with closing(sqlite3.connect(backup)) as preserved:
                compare(source, preserved, "_sqlx_migrations", "_sqlx_migrations")
            subprocess.run([binary, "home", "export", str(root / "reopened")], env=env, check=True)
            with closing(sqlite3.connect(root / "reopened/state.db")) as after:
                assert after.execute("PRAGMA integrity_check").fetchall() == [("ok",)]
                assert not after.execute("PRAGMA foreign_key_check").fetchall()
                for table in TABLES:
                    compare(source, after, table, "historical_turn_usage" if table == "usage_ledger" else table)
                compare(source, after, "_sqlx_migrations", "historical_schema_migrations")
                if version == 24:
                    assert source.execute("SELECT id,forked_from FROM sessions WHERE forked_from IS NOT NULL ORDER BY id").fetchall() == after.execute("SELECT id,forked_from FROM historical_session_origins ORDER BY id").fetchall()
                assert after.execute("SELECT count(*) FROM model_requests").fetchone() == (0,)
                assert after.execute("SELECT count(*) FROM tool_operations WHERE output_preview IS NOT NULL").fetchone() == (0,)
                unknown = after.execute("SELECT count(*) FROM tool_operations WHERE status IN ('succeeded','failed') AND output_preview IS NULL").fetchone()[0]
                print(f"{unknown} legacy outcomes lack executor previews; migration created no evidence")
        with closing(sqlite3.connect(root / "accounts.sqlite")) as copied:
            with closing(sqlite3.connect(accounts.resolve().as_uri() + "?mode=ro", uri=True)) as live:
                compare(copied, live, "gw_users", "gw_users")


def readonly(path):
    return closing(sqlite3.connect(path.resolve().as_uri() + "?mode=ro", uri=True))


def rehearse_home(source):
    """Exercise the offline CLI with a real home. No Runtime or external connector is started."""
    binary = str(ROOT / "target/debug/jeeves")
    with tempfile.TemporaryDirectory(prefix="jeeves-home-rehearsal-") as directory:
        root = Path(directory)
        bundle = root / "export"
        def command(home, action, check=True):
            result = subprocess.run([binary, "home", action, str(bundle)],
                                    env=dict(os.environ, JEEVES_HOME=str(home)),
                                    capture_output=True, text=True)
            if check and result.returncode:
                raise RuntimeError(result.stderr.strip())
            return result
        with readonly(source / "state.db") as db:
            source_version, = db.execute("SELECT max(version) FROM _sqlx_migrations").fetchone()
        command(source, "export")
        manifest = json.loads((bundle / "jeeves-home.json").read_text())
        assert manifest["schema"] == source_version and manifest["format"] == 2
        with readonly(source / "state.db") as db:
            assert db.execute("SELECT max(version) FROM _sqlx_migrations").fetchone() == (source_version,)

        extra = bundle / "cutover-unlisted-fixture"
        with extra.open("x") as file:
            file.write("unlisted")
        refused = root / "refused"
        rejected = command(refused, "import", check=False)
        assert rejected.returncode and "inventory differs" in rejected.stderr
        assert not (refused / "state.db").exists()
        extra.unlink()
        tables = ("sessions", "chat_log", "agent_tasks", "task_runs", "task_artifacts",
                  "task_sources", "task_dependencies", "task_verifications", "tool_operations",
                  "approval_log", "receipts", "model_requests", "schedule_jobs", "schedule_completions")
        with readonly(bundle / "state.db") as before:
            originals = set(name for name, in before.execute("SELECT name FROM sqlite_schema WHERE type='table'"))
            preserved = {}
            for name in tables:
                if name in originals:
                    columns = [r[1] for r in before.execute(f"PRAGMA table_info({quoted(name)})")]
                    preserved[name] = (columns, fingerprint(before, name, columns))
            for trial in ("first", "second"):
                imported = root / trial
                command(imported, "import")
                with readonly(imported / "state.db") as after:
                    assert after.execute("PRAGMA integrity_check").fetchall() == [("ok",)]
                    assert not after.execute("PRAGMA foreign_key_check").fetchall()
                    target, = after.execute("SELECT max(version) FROM _sqlx_migrations").fetchone()
                    for name, (columns, expected) in preserved.items():
                        assert fingerprint(after, name, columns) == expected, name
                    if "model_attempts" not in originals:
                        assert after.execute("SELECT count(*) FROM model_attempts").fetchone() == (0,)
                if source_version != target:
                    backup = imported / f"state.db.pre-{target}"
                    with readonly(backup) as rollback:
                        assert rollback.execute("SELECT max(version) FROM _sqlx_migrations").fetchone() == (source_version,)
                        for name, (columns, expected) in preserved.items():
                            assert fingerprint(rollback, name, columns) == expected, name
            print(json.dumps(dict(sourceSchema=source_version, targetSchema=target,
                                  verifiedBundleFiles=len(manifest["sha256"]), imports=2,
                                  damagedImportRejected=True, rollbackChecked=source_version != target,
                                  preservedRows={k: v[1][0] for k, v in preserved.items()})))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("state", type=Path, nargs="?")
    parser.add_argument("accounts", type=Path, nargs="?")
    parser.add_argument("--home", type=Path, help="rehearse a current baseline home with offline copies")
    args = parser.parse_args()
    if args.home and not (args.state or args.accounts):
        rehearse_home(args.home)
    elif args.state and args.accounts and not args.home:
        run(args.state, args.accounts)
    else:
        parser.error("specify --home DIR or both historical state and accounts databases")
