"""Dependency boundaries for workspace crates, in target Core order."""

# Direct internal production edges. An addition is an architectural decision.
PRODUCTION = {
    "protocol-noop-macros": (),
    "protocol": ("protocol-noop-macros",),
    "kernel": (),
    "security": ("protocol", "state"),
    "context": ("config", "protocol", "provider"),
    "personal-ops": ("kernel", "memory", "state", "tool-api"),
    "planner": ("provider",),
    "hooks": ("tool-api",),
    "tool-api": ("kernel", "protocol", "provider", "state", "workspace"),
    "workspace": (),
    "engine-host": ("exec-hybrid", "exec-workflow", "personal-ops", "exec-autonomous", "config", "connector", "context", "device-hosts", "harness", "hooks", "kernel", "loop", "mcp", "memory", "protocol", "provider", "runtime", "state", "tools", "verification", "workspace"),
    "assistant": ("exec-hybrid", "exec-workflow", "personal-ops", "exec-autonomous", "config", "connector", "kernel", "engine-host", "engine-local", "loop", "memory", "mcp", "packs", "protocol", "provider", "research-pack", "runtime", "state", "tools", "verification", "workspace"),
    "config": ("kernel", "protocol"),
    "state": ("kernel", "workspace"),
    "provider": ("config", "kernel", "protocol", "state"),
    "memory": ("config", "protocol", "provider", "state", "tool-api"),
    "loop": ("config", "kernel", "provider", "workspace"),
    "verification": ("kernel", "protocol", "state", "tools", "workspace"),
    "tools": ("kernel", "protocol", "provider", "state", "tool-api", "workspace"),
    "mcp": ("config", "connector", "protocol", "state", "tool-api", "workspace"),
    "connector": ("kernel", "config", "protocol", "state", "tool-api"),
    "device-hosts": ("config", "protocol", "provider", "state", "tool-api"),
    "runtime": ("harness", "security", "config", "context", "hooks", "kernel", "loop", "memory", "protocol", "provider", "state", "tools", "verification", "workspace"),
    "harness": ("config", "context", "hooks", "kernel", "loop", "planner", "protocol", "provider", "state", "tools", "verification"),
    "exec-autonomous": ("config", "context", "harness", "hooks", "kernel", "loop", "memory", "protocol", "provider", "runtime", "state", "tools", "verification"),
    "exec-workflow": ("kernel", "runtime"),
    "exec-hybrid": ("kernel", "runtime"),
    "reconciliation": ("kernel",),
    "reconciliation-agent": ("config", "exec-hybrid", "exec-workflow", "kernel", "provider", "reconciliation", "runtime", "exec-autonomous"),
    "packs": ("verification",),
    "research-pack": ("kernel", "protocol", "state", "tool-api", "verification", "workspace"),
    "ops": ("channels", "client", "config", "connector", "mcp", "memory", "protocol"),
    "client": ("protocol",),
    "channels": ("state", "client", "protocol"),
    "engine-local": ("exec-autonomous", "config", "harness", "hooks", "kernel", "loop", "mcp", "provider", "research-pack", "runtime", "state", "tools", "verification"),
    "app-server": ("runtime", "assistant", "config", "engine-host", "mcp", "memory", "protocol", "state"),
    "eval-runner": ("app-server", "config", "protocol", "provider", "state", "tools"),
    "cli": ("app-server", "client", "config", "connector", "engine-local", "eval-runner", "mcp", "memory", "ops", "protocol", "provider", "state", "tools", "workspace"),
}
TEST_ONLY = {"hooks": ("state",), "loop": ("memory", "state", "tools"), "eval-runner": ("memory",)}

CORE_ORDER = [
    ("protocol-noop-macros", "protocol", "kernel", "workspace"),
    ("config",), ("state",), ("provider",), ("security",),
    ("tool-api", "tools", "mcp", "connector", "device-hosts", "hooks"),
    ("memory",), ("context",), ("verification",), ("planner",),
    ("loop", "harness"), ("runtime",),
]
RANK = {name: rank for rank, group in enumerate(CORE_ORDER) for name in group}
