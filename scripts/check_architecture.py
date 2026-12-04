#!/usr/bin/env python3
"""Guard the Jeeves target architecture and its one-way crate boundaries.

A violation reports the correct destination, not just "forbidden" — the message
is meant to steer the next edit the way a lint error steers an agent mid-task.
"""
from __future__ import annotations

import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# Credential storage and launching the OAuth browser are OS-capability adapters,
# not agent behaviour or state. Everywhere else the engine stays platform-free.
CFG_ALLOWLIST = {
    "core/config/src/models.rs",
    "core/connector/src/feishu_oauth.rs",
}
# Direct internal production edges. An addition is an architectural decision.
PRODUCTION = {
    "protocol-noop-macros": (),
    "settings": (),
    "protocol": ("protocol-noop-macros", "settings"),
    "kernel": (),
    "hooks": ("tool-api",),
    "tool-api": ("kernel", "protocol", "provider", "state", "workspace"),
    "workspace": (),
    "engine-host": ("autonomous", "config", "connector", "device-hosts", "harness", "hooks", "kernel", "loop", "mcp", "memory", "protocol", "provider", "runtime", "state", "tools", "verification", "workspace"),
    "assistant": ("autonomous", "config", "connector", "kernel", "engine-host", "engine-local", "loop", "memory", "mcp", "packs", "protocol", "provider", "research-pack", "runtime", "state", "tools", "verification", "workspace"),
    "config": ("settings",),
    "state": ("kernel", "workspace"),
    "provider": ("config", "kernel", "protocol"),
    "memory": ("config", "protocol", "provider", "state"),
    "loop": ("kernel", "provider", "workspace"),
    "verification": ("kernel", "protocol", "state", "tools", "workspace"),
    "tools": ("kernel", "memory", "protocol", "provider", "state", "tool-api", "workspace"),
    "mcp": ("config", "connector", "protocol", "state", "tool-api", "workspace"),
    "connector": ("config", "protocol", "state", "tool-api"),
    "device-hosts": ("config", "protocol", "provider", "state", "tool-api"),
    "runtime": ("config", "kernel", "loop", "memory", "protocol", "provider", "state", "tools", "verification", "workspace"),
    "harness": ("config", "hooks", "kernel", "loop", "memory", "protocol", "provider", "runtime", "state", "tools", "verification"),
    "autonomous": ("config", "harness", "hooks", "kernel", "loop", "memory", "protocol", "provider", "runtime", "state", "tools", "verification"),
    "strategies": ("kernel",),
    "profiles": ("kernel",),
    "reconciliation": ("kernel",),
    "reconciliation-agent": ("kernel", "profiles", "provider", "reconciliation", "runtime", "strategies"),
    "packs": ("verification",),
    "research-pack": ("kernel", "protocol", "state", "tool-api", "verification", "workspace"),
    "ops": ("channels", "client", "config", "connector", "mcp", "memory", "protocol"),
    "client": ("protocol",),
    "channels": ("client", "config", "protocol"),
    "engine-local": ("config", "harness", "hooks", "kernel", "loop", "mcp", "provider", "research-pack", "runtime", "state", "tools", "verification"),
    "app-server": ("assistant", "config", "engine-host", "mcp", "memory", "protocol", "state"),
    "eval-runner": ("app-server", "config", "protocol", "provider", "state", "tools"),
    "cli": ("app-server", "client", "config", "connector", "engine-local", "eval-runner", "mcp", "memory", "ops", "protocol", "provider", "state", "tools", "workspace"),
}
TEST_ONLY = {"hooks": ("state",), "loop": ("state", "tools"), "eval-runner": ("memory",)}
errors: list[str] = []
GRAPH_DOCS = ("docs/architecture.md", "docs/architecture.zh.md")
GRAPH_START, GRAPH_END = "<!-- crate-graph:start -->", "<!-- crate-graph:end -->"
OPTIONAL = " (optional)"


def rel(path: Path) -> str:
    return path.relative_to(ROOT).as_posix()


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
            below_product = ("core/", "protocol/", "execution/", "profiles/", "capabilities/")
            if manifest.startswith(below_product) and target_manifest.startswith("products/"):
                errors.append(f"{name}: a reusable layer cannot depend on product {target}")
            if manifest.startswith(("core/", "protocol/")) and not target_manifest.startswith(("core/", "protocol/")):
                errors.append(f"{name}: Core and protocol cannot depend on {target}")
            if manifest.startswith(("execution/", "profiles/", "capabilities/")) and not target_manifest.startswith(("core/", "protocol/")):
                errors.append(f"{name}: strategies, profiles and capabilities use Core contracts, not {target}")
            if name == "jeeves-reconciliation-agent" and target_manifest.startswith("products/"):
                errors.append(f"{name}: reference host cannot link another product {target}")
            allowed = set(PRODUCTION[crate]) if kind in ("normal", "dev") else set()
            if kind == "dev":
                allowed.update(TEST_ONLY.get(crate, ()))
            if target.removeprefix("jeeves-") not in allowed:
                errors.append(f"{name}: forbidden {kind} dependency on {target}; "
                              "move the implementation to its owning layer or revise the documented boundary")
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
    allowed = {host, "jeeves-kernel", "jeeves-config", "jeeves-settings"}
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
    host = ROOT / "products/engine-host/src"
    for src in sorted(host.rglob("*.rs")):
        if src.name.endswith("tests.rs") or "tests" in src.parts:
            continue
        for lineno, line in enumerate(src.read_text(encoding="utf-8").splitlines(), 1):
            if pattern.search(line):
                errors.append(
                    f"{rel(src)}:{lineno}: engine-host touches assistant product storage. "
                    "Move it to products/assistant and mount it through AssistantExtension."
                )


def check_assistant_host_seam() -> None:
    """The assistant reaches the host only through AssistantHost and EventOutlet, never Server."""
    pattern = re.compile(r"\b(?:Server|EventSink)\b")
    product = ROOT / "products/assistant/src"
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
    lib = ROOT / "products/engine-host/src/lib.rs"
    for lineno, line in enumerate(lib.read_text(encoding="utf-8").splitlines(), 1):
        if re.search(r"pub use [\w:]+::\*\s*;", line):
            errors.append(
                f"{rel(lib)}:{lineno}: glob re-export. List each public name in `workbench` "
                "so the host's API stays a decision, not an accident."
            )


# Files that own a database other than state.db, so their SQL cannot live in jeeves-state.
SQL_PRIVATE_DB = {
    "products/engine-local/src/store.rs": "standalone Engine runs.sqlite and receiver inbox",
    "products/channels/src/lark_inbox.rs": "Lark channel's own inbox database",
    "core/tools/src/code_map.rs": "throwaway in-memory FTS index, no persistent state",
}


def check_sql_baseline() -> None:
    """Raw SQL belongs in jeeves-state. Outside it the count may only go down.

    `scripts/sql_baseline.json` lists the non-test files that still call `sqlx::query` and how
    many times, counting only code before the first `#[cfg(test)]`. A file may drop below its number (lower it in the same change) but never rise,
    and a file missing from the list may not start.
    """
    baseline = json.loads((ROOT / "scripts/sql_baseline.json").read_text(encoding="utf-8"))
    roots = ["core", "products", "execution", "profiles", "capabilities", "evaluation", "protocol"]
    for root in roots:
        for src in sorted((ROOT / root).rglob("*.rs")):
            path = rel(src)
            if "/target/" in path or path.startswith("core/state/"):
                continue
            if path in SQL_PRIVATE_DB:
                continue
            if src.name.endswith(("tests.rs", "_test.rs")) or "/tests/" in path:
                continue
            production = src.read_text(encoding="utf-8").split("#[cfg(test)]")[0]
            found = len(re.findall(r"sqlx::query", production))
            allowed = baseline.get(path, 0)
            if found > allowed:
                errors.append(
                    f"{path}: {found} raw `sqlx::query` calls, baseline {allowed}. "
                    "Put the query in jeeves-state and call it from here."
                )
            elif found < allowed:
                errors.append(
                    f"{path}: raw SQL dropped to {found} (baseline {allowed}); "
                    f"lower it in scripts/sql_baseline.json."
                )


def check_platform_cfg() -> None:
    sources = [*ROOT.glob("core/*/src/**/*.rs"), *ROOT.glob("capabilities/*/src/**/*.rs"), *ROOT.glob("products/*/src/**/*.rs"), *ROOT.glob("execution/*/src/**/*.rs"), *ROOT.glob("profiles/*/src/**/*.rs"), *ROOT.glob("evaluation/runner/src/**/*.rs"), *ROOT.glob("protocol/src/**/*.rs"), *ROOT.glob("protocol/*/src/**/*.rs")]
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
    packages = check_crate_edges()
    sync_graph_docs(packages, write="--write" in sys.argv[1:])
    check_minimal_engine()
    check_round_storage()
    check_host_product_boundary()
    check_assistant_host_seam()
    check_host_exports()
    check_sql_baseline()
    check_platform_cfg()
    check_ts_edges()
    check_desktop_imports()
    if errors:
        print("architecture boundaries violated:")
        for error in errors:
            print(f"  - {error}")
        sys.exit(1)
    print("architecture boundaries OK")


if __name__ == "__main__":
    main()
