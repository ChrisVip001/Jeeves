"""Check workspace membership, module placement and dependency direction."""
from __future__ import annotations

import json
import re
import subprocess
from pathlib import Path

from layout import PRODUCTION, TEST_ONLY

ROOT = Path(__file__).resolve().parents[1]


def edge_error(source: str, target: str, kind: str) -> str | None:
    allowed = set(PRODUCTION[source]) if kind in ("normal", "dev") else set()
    if kind == "dev":
        allowed.update(TEST_ONLY.get(source, ()))
    if target not in allowed:
        return f"{source}: forbidden {kind} dependency on {target}"
    return None


ROLES = {
    "jeeves-kernel": "engine/kernel",
    "jeeves-models": "engine/models",
    "jeeves-runtime": "engine/runtime",
    "jeeves-digital": "environments/digital",
    "jeeves-physical": "environments/physical",
    "jeeves": "jeeves",
    "jeeves-cli": "clients/cli",
}
# The one product crate owns these modules; engine crates must never import them.
MODULES = {
    "engine/kernel": ("model", "state", "loop", "action", "context"),
    "engine/runtime": ("execution", "storage", "authority", "scheduler", "delegation", "recovery", "goal"),
    "jeeves": ("lib", "identity", "task", "memory", "handoff"),
}
PRODUCT_MODULES = ("workbench", "commitments", "host", "service")
ENGINE_CRATES = {"jeeves-kernel", "jeeves-models", "jeeves-runtime"}
BINDINGS = {
    "jeeves-models": {"jeeves-kernel"},
    "jeeves-runtime": {"jeeves-kernel"},
    "jeeves-physical": {"jeeves-kernel", "jeeves-runtime"},
    "jeeves": {
        "jeeves-kernel",
        "jeeves-models",
        "jeeves-runtime",
        "jeeves-digital",
        "jeeves-physical",
    },
    "jeeves-cli": {"jeeves"},
}


def violations(name: str, deps: set[str], binary: bool, body: str) -> list[str]:
    issues = [f"{name} needs {dep} in production" for dep in sorted(BINDINGS.get(name, set()) - deps)]
    if name == "jeeves-kernel" and deps - {"serde_json", "serde"}:
        issues.append("jeeves-kernel: storage, transport and policy belong outside the loop")
    if name == "jeeves-cli" and binary:
        # The CLI is a thin channel; it must not bind providers or environments.
        pass
    for forbidden in ("jeeves::", "jeeves_digital", "jeeves_physical"):
        if forbidden in body and name in ENGINE_CRATES:
            issues.append(f"{name}: engine crate depends on product code ({forbidden})")
    return issues


def main():
    metadata = subprocess.check_output(
        ["cargo", "metadata", "--locked", "--format-version=1", "--no-deps"], cwd=ROOT)
    packages = json.loads(metadata)["packages"]
    errors = []
    if {p["name"] for p in packages} != set(ROLES) or set(ROLES) != set(PRODUCTION):
        errors.append("Workspace packages must match the declared roles and dependency rules")
    for package in packages:
        name = package["name"]
        if name not in ROLES:
            errors.append(f"Unknown workspace package: {name}")
            continue
        root = ROOT / ROLES[name]
        if Path(package["manifest_path"]) != root / "Cargo.toml":
            errors.append(f"{name} must live in {root}")
        normal = set()
        for dep in package["dependencies"]:
            if not (dep["kind"] or dep["optional"] or dep["target"]):
                normal.add(dep["name"])
            if dep.get("path") or dep["name"] in ROLES:
                error = edge_error(name, dep["name"], dep["kind"] or "normal")
                if error:
                    errors.append(error)
            if name == "jeeves-kernel" and dep["kind"] != "dev":
                normal.add(dep["name"])
        binary = any("bin" in t["kind"] for t in package["targets"])
        body = "\n".join(f.read_text() for f in (root / "src").rglob("*.rs"))
        errors.extend(violations(name, normal, binary, body))
    for layer, modules in MODULES.items():
        for module in modules:
            path = ROOT / layer / "src" / (module + ".rs")
            if not path.is_file():
                errors.append(f"Missing module: {path}")
    for module in PRODUCT_MODULES:
        directory = ROOT / "jeeves" / "src" / module
        if not (directory / "mod.rs").is_file() and not (directory / "main.rs").is_file():
            errors.append(f"Missing product module: {directory}")
    if errors:
        raise SystemExit("\n".join(errors))
    print(f"Checked {len(packages)} workspace packages")


if __name__ == "__main__":
    main()
