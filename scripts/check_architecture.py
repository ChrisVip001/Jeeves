#!/usr/bin/env python3
"""Guard the Jeeves target architecture and its one-way crate boundaries.

A violation reports the correct destination, not just "forbidden" — the message
is meant to steer the next edit the way a lint error steers an agent mid-task.
"""
from __future__ import annotations

import json
import re
import sqlite3
import subprocess
import sys
from pathlib import Path

from layout import PRODUCTION, RANK, TEST_ONLY, product_boundary, workspace_source_roots

ROOT = Path(__file__).resolve().parent.parent

# Credential storage and launching the OAuth browser are OS-capability adapters,
# not agent behaviour or state. Everywhere else the engine stays platform-free.
CFG_ALLOWLIST = {
    "core/config/src/models.rs",
    "core/connectors/src/feishu_oauth.rs",
}
errors: list[str] = []
GRAPH_DOCS = ("docs/architecture.md", "docs/architecture.zh.md")
GRAPH_START, GRAPH_END = "<!-- crate-graph:start -->", "<!-- crate-graph:end -->"
OPTIONAL = " (optional)"


def rel(path: Path) -> str:
    return path.relative_to(ROOT).as_posix()


def edge_error(source: str, target: str, kind: str) -> str | None:
    if source in RANK and target in RANK and RANK[source] < RANK[target]:
        return f"{source}: upward {kind} dependency on {target}"
    allowed = set(PRODUCTION[source]) if kind in ("normal", "dev") else set()
    if kind == "dev":
        allowed.update(TEST_ONLY.get(source, ()))
    if target not in allowed:
        return f"{source}: forbidden {kind} dependency on {target}"
    return None


def check_crate_edges() -> list[dict]:
    result = subprocess.run(
        ["cargo", "metadata", "--locked", "--format-version=1", "--no-deps"],
        cwd=ROOT, check=True, capture_output=True, text=True,
    )
    packages = json.loads(result.stdout)["packages"]
    members = {p["name"] for p in packages}
    cache_stage = (ROOT / "Dockerfile").read_text().split("COPY core ./core")[0]
    copied = set(re.findall(r"^COPY (\S+/Cargo\.toml) ", cache_stage, re.MULTILINE))
    for package in packages:
        manifest = rel(Path(package["manifest_path"]))
        if manifest not in copied:
            errors.append(f"Docker dependency build is missing the workspace manifest {manifest}")
        name = package["name"]
        crate = name.removeprefix("jeeves-")
        if crate not in PRODUCTION:
            errors.append(f"{name}: assign the new workspace member a dependency boundary")
            continue
        for dep in package["dependencies"]:
            target = dep["name"]
            if target not in members:
                continue
            kind = dep["kind"] or "normal"
            target_manifest = rel(Path(next(p["manifest_path"] for p in packages if p["name"] == target)))
            if violation := product_boundary(manifest, target_manifest):
                errors.append(f"{manifest}: {violation}")
            below_product = ("core/", "protocol/", "execution/", "profiles/", "capabilities/")
            if manifest.startswith(below_product) and target_manifest.startswith("products/"):
                errors.append(f"{name}: a reusable layer cannot depend on product {target}")
            if manifest.startswith(("core/", "protocol/")) and not target_manifest.startswith(("core/", "protocol/")):
                errors.append(f"{name}: Core and protocol cannot depend on {target}")
            if manifest.startswith(("execution/", "profiles/", "capabilities/")) and not target_manifest.startswith(("core/", "protocol/")):
                errors.append(f"{name}: strategies, profiles and capabilities use Core contracts, not {target}")
            if name == "jeeves-reconciliation-agent" and target_manifest.startswith("products/"):
                errors.append(f"{name}: reference host cannot link another product {target}")
            if error := edge_error(crate, target.removeprefix("jeeves-"), kind):
                errors.append(error)
    return packages


def render_graph(packages: list[dict]) -> str:
    """One line per crate from locked Cargo metadata: normal edges inside the workspace."""
    members = {p["name"] for p in packages}
    edges: dict[str, dict[str, bool]] = {}
    for package in packages:
        deps: dict[str, bool] = {}
        for dep in package["dependencies"]:
            if dep["name"] in members and (dep["kind"] or "normal") == "normal":
                deps[dep["name"]] = deps.get(dep["name"], True) and bool(dep["optional"])
        edges[package["name"]] = deps
    depth: dict[str, int] = {}

    def level(name: str) -> int:
        if name not in depth:
            depth[name] = 1 + max((level(d) for d in edges[name]), default=-1)
        return depth[name]

    order = sorted(edges, key=lambda n: (level(n), n))
    short = lambda n: n.removeprefix("jeeves-")
    width = max(len(short(n)) for n in order)
    lines = []
    for name in order:
        deps = ", ".join(short(d) + (OPTIONAL if opt else "") for d, opt in sorted(edges[name].items()))
        lines.append(f"{short(name):<{width}} → {deps or '∅'}")
    return "\n".join(lines)


def sync_graph_docs(packages: list[dict], write: bool) -> None:
    graph = render_graph(packages)
    for doc in GRAPH_DOCS:
        path = ROOT / doc
        text = path.read_text(encoding="utf-8")
        start, end = text.find(GRAPH_START), text.find(GRAPH_END)
        if start < 0 or end < start:
            errors.append(f"{doc}: missing the {GRAPH_START} / {GRAPH_END} markers around the crate graph")
            continue
        head = text[: start + len(GRAPH_START)]
        updated = f"{head}\n```text\n{graph}\n```\n{text[end:]}"
        if updated == text:
            continue
        if write:
            path.write_text(updated, encoding="utf-8")
        else:
            errors.append(f"{doc}: the crate dependency graph is stale; run `python3 scripts/check_architecture.py --write`")


def check_minimal_engine() -> None:
    host = "jeeves-engine-local"
    result = subprocess.run(
        ["cargo", "tree", "--locked", "-p", host, "--no-default-features", "--edges",
         "normal,build", "--prefix", "none", "--format", "{p}|{f}"],
        cwd=ROOT, check=True, capture_output=True, text=True,
    )
    allowed = {host, "jeeves-state", "jeeves-workspace", "jeeves-kernel", "jeeves-config", "jeeves-protocol", "jeeves-protocol-noop-macros"}
    for row in set(result.stdout.splitlines()):
        package, features = row.split("|", 1)
        name = package.split()[0]
        if name.startswith("jeeves-") and name not in allowed:
            errors.append(f"{host}: the minimal build links {name}; put that capability behind a feature")
        if name in allowed and features.removesuffix(" (*)").strip():
            errors.append(f"{host}: unexpected minimal build features for {name}: {features}")


def check_round_storage() -> None:
    harness = ROOT / "core/harness/src"
    for src in [harness / "driver.rs", *(harness / "driver").rglob("*.rs")]:
        if re.search(r"\b(?:sqlx|jeeves_state)\s*::", src.read_text()):
            errors.append(f"{rel(src)}: access round storage through RoundLedger")


def check_host_product_boundary() -> None:
    """The workbench host must not own assistant product state; mount it via AssistantExtension."""
    pattern = re.compile(r"responsibility_runs|periodic_runs|jeeves_state::responsibility|(?i:feishu)")
    host = ROOT / "products/cli/engine-host/src"
    for src in sorted(host.rglob("*.rs")):
        if src.name.endswith("tests.rs") or "tests" in src.parts:
            continue
        for lineno, line in enumerate(src.read_text(encoding="utf-8").splitlines(), 1):
            if pattern.search(line):
                errors.append(
                    f"{rel(src)}:{lineno}: engine-host touches assistant product storage. "
                    "Move it to products/cli/assistant and mount it through AssistantExtension."
                )


def check_assistant_host_seam() -> None:
    """The assistant reaches the host only through AssistantHost and EventOutlet, never Server."""
    pattern = re.compile(r"\b(?:Server|EventSink)\b")
    product = ROOT / "products/cli/assistant/src"
    for src in sorted(product.rglob("*.rs")):
        if src.name.endswith("tests.rs") or "tests" in src.parts:
            continue
        depth, skipping, opened = 0, False, False
        for lineno, line in enumerate(src.read_text(encoding="utf-8").splitlines(), 1):
            if skipping:
                depth += line.count("{") - line.count("}")
                opened = opened or "{" in line
                if (opened and depth <= 0) or (not opened and line.rstrip().endswith(";")):
                    skipping = False
                continue
            if line.strip() == "#[cfg(test)]":
                depth, skipping, opened = 0, True, False
                continue
            if pattern.search(line):
                errors.append(
                    f"{rel(src)}:{lineno}: the assistant names the concrete host. "
                    "Take `&dyn AssistantHost` / `&dyn EventOutlet` instead."
                )


def check_host_exports() -> None:
    """engine-host lists its public surface; a glob re-export would make every module public API."""
    lib = ROOT / "products/cli/engine-host/src/lib.rs"
    for lineno, line in enumerate(lib.read_text(encoding="utf-8").splitlines(), 1):
        if re.search(r"pub use [\w:]+::\*\s*;", line):
            errors.append(
                f"{rel(lib)}:{lineno}: glob re-export. List each public name in `workbench` "
                "so the host's API stays a decision, not an accident."
            )


# Files that own a database other than state.db, so their SQL cannot live in jeeves-state.
SQL_PRIVATE_DB = {
    "products/cli/engine-local/src/store.rs": "independent receiver inbox",
    "capabilities/coding/src/code_map.rs": "throwaway in-memory FTS index, no persistent state",
}


def check_sql_ownership() -> None:
    """All production queries against state.db belong to the state crate."""
    for root in workspace_source_roots(ROOT):
        for src in sorted(root.rglob("*.rs")):
            path = rel(src)
            if path.startswith("core/state/") or path in SQL_PRIVATE_DB:
                continue
            if src.name.endswith(("tests.rs", "_test.rs")) or "/tests/" in path:
                continue
            production = src.read_text(encoding="utf-8").split("#[cfg(test)]")[0]
            if re.search(r"sqlx::query", production):
                errors.append(f"{path}: place state.db queries in jeeves-state.")


def check_schema_ownership() -> None:
    migrations = sorted((ROOT / "core/state/migrations").glob("*.sql"))
    owners = {}
    def declare(table, owner):
        if table in owners:
            errors.append(f"{table}: declared by both {owners[table]} and {owner}")
        owners[table] = owner

    db = sqlite3.connect(":memory:")
    try:
        for migration in migrations:
            sql = migration.read_text(encoding="utf-8")
            db.executescript(sql)
            for owner, names in re.findall(r"^-- owner (memory|ledger|runtime): (.+)$", sql, re.M):
                for table in names.split(", "):
                    declare(table, owner)
        tables = {name for name, in db.execute(
            "SELECT name FROM pragma_table_list WHERE schema='main' AND type IN ('table','virtual') AND name NOT LIKE 'sqlite_%'"
        )}
        for name, in db.execute("SELECT name FROM sqlite_master WHERE type='view'"):
            db.execute(f'SELECT * FROM "{name}" LIMIT 0')
        for table in tables:
            for fk in db.execute(f'PRAGMA foreign_key_list("{table}")'):
                if fk[2] not in tables:
                    errors.append(f"{table}: unresolved foreign key to {fk[2]}")
    finally:
        db.close()
    for file in (ROOT / "capabilities").glob("*/capability.toml"):
        block = re.search(r"^\[state\]\s+tables\s*=\s*\[([^\]]*)\]", file.read_text(), re.M)
        if block:
            for table in re.findall(r'"(\w+)"', block[1]):
                if not table.startswith(file.parent.name.replace("-", "_") + "_"):
                    errors.append(f"{file}: capability table lacks owner prefix: {table}")
                declare(table, file.parent.name)
    for table in sorted(tables.symmetric_difference(owners.keys())):
        errors.append(f"{table}: schema and declared table ownership differ")


def check_platform_cfg() -> None:
    sources = [p for root in workspace_source_roots(ROOT) for p in root.rglob("*.rs")]
    for src in sorted(sources):
        path = rel(src)
        if path in CFG_ALLOWLIST:
            continue
        for lineno, line in enumerate(src.read_text(encoding="utf-8").splitlines(), 1):
            if "#[cfg(" in line and "target_os" in line:
                errors.append(
                    f"{path}:{lineno}: platform `cfg` in the engine. "
                    "Platform differences live in shells/adapters; if this is an OS "
                    "capability (credentials, browser), extend `CFG_ALLOWLIST` with "
                    "a reason in AGENTS.md instead of spreading it."
                )


def check_ts_edges() -> None:
    packages: dict[str, set[str]] = {}
    workspace = json.loads((ROOT / "package.json").read_text(encoding="utf-8"))
    for package in workspace["workspaces"]:
        manifest = ROOT / package / "package.json"
        data = json.loads(manifest.read_text(encoding="utf-8"))
        name = data.get("name", rel(manifest))
        deps = set(data.get("dependencies", {})) | set(data.get("devDependencies", {}))
        packages[name] = {d for d in deps if d.startswith("@jeeves/")}

    if packages.get("@jeeves/client"):
        errors.append(
            "@jeeves/client must not depend on another @jeeves package: it is the "
            "shared bottom of the TS graph (transport + generated protocol types)."
        )
    shells = {"@jeeves/dashboard", "@jeeves/browser-worker"}
    for name, deps in packages.items():
        for dep in deps & shells:
            if dep != name:
                errors.append(
                    f"{name} depends on {dep}. Shells never import another shell — "
                    "share UI through the dashboard's `src/ui` and types through "
                    "`@jeeves/client`."
                )


def product_edge(source, target):
    products = ROOT / "products"
    for path in (source, target):
        if products not in path.parents:
            return None
    owner, imported = (path.relative_to(products).parts[0] for path in (source, target))
    return f"{owner} imports product {imported}" if owner != imported else None


def check_product_imports() -> None:
    products = ROOT / "products"
    imports = re.compile(r"""(?:from\s*|import\s*(?:\(\s*)?|require\(\s*)["'](\.[^"']+)["']""")
    go_import = re.compile(r'"jeeves/(products/[^"]+)"')
    for source_root in (products / "web/src", products / "desktop/src", products / "browser-worker/src", products / "agent-server"):
        for src in source_root.rglob("*"):
            if src.suffix not in {".go", ".js", ".mjs", ".ts", ".tsx", ".vue"}:
                continue
            body = src.read_text(encoding="utf-8")
            targets = ([ROOT / path for path in go_import.findall(body)] if src.suffix == ".go"
                       else [(src.parent / path).resolve() for path in imports.findall(body)])
            for target in targets:
                violation = product_edge(src, target)
                if violation:
                    errors.append(f"{rel(src)}: {violation}")


def check_desktop_imports() -> None:
    for src in sorted((ROOT / "products/desktop").rglob("*.ts")):
        if "node_modules" in src.parts or "dist" in src.parts:
            continue
        for lineno, line in enumerate(src.read_text(encoding="utf-8").splitlines(), 1):
            if re.search(r"from\s+['\"]@jeeves/", line):
                errors.append(
                    f"{rel(src)}:{lineno}: desktop imports a TS package. The native "
                    "shell starts `jeeves runtime` and loads its address; it does "
                    "not link the browser front end."
                )


def main() -> None:
    for source in (ROOT / "profiles").rglob("*"):
        if source.is_file() and source.suffix not in {".toml", ".md"} and not source.name.startswith("."):
            errors.append(f"{rel(source)}: profiles only contain configuration and persona data")
    packages = check_crate_edges()
    sync_graph_docs(packages, write="--write" in sys.argv[1:])
    check_minimal_engine()
    check_round_storage()
    check_host_product_boundary()
    check_assistant_host_seam()
    check_host_exports()
    check_sql_ownership()
    check_schema_ownership()
    check_platform_cfg()
    check_ts_edges()
    check_desktop_imports()
    check_product_imports()
    if errors:
        print("architecture boundaries violated:")
        for error in errors:
            print(f"  - {error}")
        sys.exit(1)
    print("architecture boundaries OK")


if __name__ == "__main__":
    main()
