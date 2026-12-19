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


# Required production bindings, independent of the list of permissible edges.
# Losing a binding (including demoting it to a dev dependency) is a regression.
ROLES = {
    "agent-kernel": "kernel",
    "agent-context": "context",
    "agent-models": "adapters/models",
    "agent-protocol": "protocol",
    "agent-runtime": "runtime",
    "agent-digital": "environments/digital",
    "agent-physical": "environments/physical",
    "agent-local": "hosts/local",
    "agent-device": "hosts/device",
    "agent-cli": "clients/cli",
    **{f"agent-{role}": f"agents/{role}" for role in ("general", "personal", "robot")},
}
MODULES = {
    "kernel": ("model", "state", "loop", "action"),
    "runtime": ("execution", "storage", "authority", "scheduler", "delegation", "recovery"),
    "protocol": ("product", "delegation"),
}
BINDINGS = {
    "agent-context": {"agent-kernel"},
    "agent-runtime": {"agent-kernel", "agent-protocol"},
    "agent-local": {"agent-runtime", "agent-general", "agent-personal", "agent-digital", "agent-models"},
    "agent-device": {"agent-robot", "agent-physical"},
    "agent-cli": {"agent-local", "agent-protocol"},
    **{p: {"agent-runtime", "agent-protocol"} for p, d in ROLES.items() if d.startswith("agents/")},
}


def violations(name: str, deps: set[str], binary: bool, body: str) -> list[str]:
    issues = [f"{name} needs {dep} in production" for dep in sorted(BINDINGS.get(name, set()) - deps)]
    if ROLES[name].startswith("agents/"):
        if binary:
            issues.append(f"{name}: put entry points in clients")
        if re.search(r"\b(Agent::(new|from_state)|Simulator::open|Digital::new|Client::new|impl Environment for)\b", body):
            issues.append(f"{name}: bind concrete environments and providers in hosts, run through runtime")
    if name == "agent-kernel" and deps - {"serde_json", "serde"}:
        issues.append("agent-kernel: storage, transport and policy belong outside the loop")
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
            if name == "agent-local" and dep["name"] == "agent-personal" and dep["kind"] is None:
                if not dep["optional"] or "dep:agent-personal" not in package["features"].get("personal", []):
                    errors.append("General must build without the Personal product")
                normal.add(dep["name"])
            if dep.get("path") or dep["name"] in ROLES:
                error = edge_error(name, dep["name"], dep["kind"] or "normal")
                if error:
                    errors.append(error)
            if name == "agent-kernel" and dep["kind"] != "dev":
                normal.add(dep["name"])
        binary = any("bin" in t["kind"] for t in package["targets"])
        body = "\n".join(f.read_text() for f in (root / "src").rglob("*.rs"))
        errors.extend(violations(name, normal, binary, body))
    for layer, modules in MODULES.items():
        for module in modules:
            path = ROOT / layer / "src" / (module + ".rs")
            if not path.is_file():
                errors.append(f"Missing module: {path}")
    if errors:
        raise SystemExit("\n".join(errors))
    print(f"Checked {len(packages)} workspace packages")


if __name__ == "__main__":
    main()
