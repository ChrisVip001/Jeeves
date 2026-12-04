"""Dependency boundaries for workspace crates, in target Core order."""

# Direct internal production edges. An addition is an architectural decision.
PRODUCTION = {
    "eval": ("model", "protocol"),
    "coding": ("tools", "state", "protocol", "verify", "runtime"),
    "channel-gateway": ("channels",),
    "protocol-noop-macros": (),
    "protocol": ("protocol-noop-macros",),
    "kernel": (),
    "security": ("protocol", "state"),
    "context": ("config", "protocol", "model"),
    "personal-ops": ("runtime", "mcp", "config", "connectors", "protocol", "verify", "kernel", "memory", "state", "tool-api"),
    "planner": ("model",),
    "hooks": ("tool-api",),
    "tool-api": ("kernel", "protocol", "model", "state", "workspace"),
    "workspace": (),
    "engine-host": ("deep-research", "coding", "exec-hybrid", "exec-workflow", "personal-ops", "exec-autonomous", "config", "connectors", "context", "computer-use", "harness", "hooks", "kernel", "loop", "mcp", "memory", "protocol", "model", "runtime", "state", "tools", "verify", "workspace"),
    "assistant": ("exec-hybrid", "exec-workflow", "personal-ops", "exec-autonomous", "config", "connectors", "kernel", "engine-host", "engine-local", "loop", "memory", "mcp", "protocol", "model", "deep-research", "runtime", "state", "tools", "verify", "workspace"),
    "config": ("kernel", "protocol"),
    "state": ("kernel", "workspace"),
    "model": ("config", "kernel", "protocol", "state"),
    "memory": ("config", "protocol", "model", "state", "tool-api"),
    "loop": ("config", "kernel", "model", "workspace"),
    "verify": ("kernel", "protocol", "state", "tools", "workspace"),
    "tools": ("kernel", "protocol", "model", "state", "tool-api", "workspace"),
    "mcp": ("config", "connectors", "protocol", "state", "tool-api", "workspace"),
    "connectors": ("kernel", "config", "protocol", "state", "tool-api"),
    "computer-use": ("runtime", "config", "protocol", "model", "state", "tool-api"),
    "runtime": ("connectors", "harness", "security", "config", "context", "hooks", "kernel", "loop", "memory", "protocol", "model", "state", "tools", "verify", "workspace"),
    "harness": ("config", "context", "hooks", "kernel", "loop", "planner", "protocol", "model", "state", "tools", "verify"),
    "exec-autonomous": ("config", "context", "harness", "hooks", "kernel", "loop", "memory", "protocol", "model", "runtime", "state", "tools", "verify"),
    "exec-workflow": ("kernel", "runtime"),
    "exec-hybrid": ("kernel", "runtime"),
    "reconciliation": ("kernel",),
    "reconciliation-agent": ("config", "exec-hybrid", "exec-workflow", "kernel", "model", "reconciliation", "runtime", "exec-autonomous"),
    "deep-research": ("runtime", "kernel", "protocol", "state", "tool-api", "verify", "workspace"),
    "ops": ("channels", "client", "config", "connectors", "mcp", "memory", "protocol"),
    "client": ("protocol",),
    "channels": ("state", "client", "protocol"),
    "engine-local": ("exec-autonomous", "config", "harness", "hooks", "kernel", "loop", "mcp", "model", "deep-research", "runtime", "state", "tools", "verify"),
    "app-server": ("runtime", "assistant", "config", "engine-host", "mcp", "memory", "protocol", "state"),
    "eval-runner": ("eval", "app-server", "config", "protocol", "model", "state", "tools"),
    "cli": ("personal-ops", "app-server", "client", "config", "connectors", "engine-local", "eval-runner", "mcp", "memory", "ops", "protocol", "model", "state", "tools", "workspace"),
}
TEST_ONLY = { "hooks": ("state",), "loop": ("memory", "state", "tools"), "eval-runner": ("memory",)}

CORE_ORDER = [
    ("protocol-noop-macros", "protocol", "kernel", "workspace"),
    ("config",), ("state",), ("model",), ("security",),
    ("tool-api", "tools", "mcp", "connectors", "hooks"),
    ("memory",), ("context",), ("verify",), ("planner",),
    ("loop", "harness"), ("runtime",), ("eval",),
]
RANK = {name: rank for rank, group in enumerate(CORE_ORDER) for name in group}

def workspace_source_roots(root):
    """Use Cargo's declared members including nested crates, without walking build directories."""
    import json
    import subprocess
    metadata = json.loads(subprocess.check_output(
        ["cargo","metadata","--locked","--offline","--no-deps","--format-version=1"],cwd=root))
    from pathlib import Path
    return [Path(package["manifest_path"]).parent / "src" for package in metadata["packages"]]


def product_boundary(source, target):
    left, right = source.split("/"), target.split("/")
    if left[0] == right[0] == "products" and left[1] != right[1]:
        return f"Product {left[1]} cannot link product {right[1]}"
    if left[0] == right[0] == "capabilities" and left[1] != right[1]:
        return f"Capability {left[1]} cannot link capability {right[1]}"
    if left[0] in {"core","execution","capabilities"} and right[0] == "examples":
        return "Shared implementation cannot depend on an example"
    return None
