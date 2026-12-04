#!/usr/bin/env python3
"""Environment variables are read in jeeves-config, at boot. Anything else must be listed here.

A tenant is a JEEVES_HOME. A value read from the process environment belongs to the host, not to
a tenant, so every read outside jeeves-config is either host-level (the same for every tenant:
PATH, the port, bundled packs) or a credential looked up by name (which must go through the
secret store once it can be backed by something other than the host environment).
A new read fails this check until someone decides which of the two it is.
"""
import pathlib
import re
import sys
from layout import workspace_source_roots

ROOT = pathlib.Path(__file__).resolve().parent.parent
READ = re.compile(r"env::var(?:_os|s)?\(\s*(\"[A-Z_]+\"|[a-z_.()]+)?")

# file -> what it reads and why that is the host's, not a tenant's.
HOST = {
    "products/channels/src/main.rs": "standalone gateway credentials, authorized scope and Runtime URL",
    "products/cli/engine-host/src/acceptance_peer.rs": "JEEVES_ACCEPTANCE_SOCKET: trusted workspace acceptance peer connected at boot",
    "core/mcp/src/live.rs": "MCP hot rebuild: JEEVES_MCP_CONFIG operator-level extra config paths, same as jeeves-mcp",
    "examples/reconciliation-agent/src/tests/gates.rs": "opt-in live model test selects the credential source while run state stays in a temporary scope",
    "products/cli/assistant/src/interaction/tests/research_replay/live.rs": "opt-in test fixture uses a dedicated DeepSeek credential from the test process",
    "capabilities/computer-use/src/browser/process.rs": "inherits the host environment for the browser child",
    "core/mcp/src/lib.rs": "JEEVES_MCP_CONFIG bundled packs; ${VAR} credentials by name",
    "core/mcp/src/capability.rs": "capability probes: JEEVES_MCP_CONFIG bundled packs; credentials looked up by name",
    "core/memory/src/skills.rs": "JEEVES_SKILL_DIRS: bundled skill packs",
    "products/cli/ops/src/lib.rs": "JEEVES_PORT and JEEVES_OPS_TOKEN: the private Runtime listener",
    "products/cli/ops/src/webhooks.rs": "hook secrets by name (credential)",
    "products/cli/ops/src/api/files.rs": "HOME for the file picker's starting point",
    "core/connectors/src/config.rs": "connector secrets by name (credential)",
    "core/tools/src/exec.rs": "PATH to find the sandbox binary",
    "core/tools/src/web.rs": "search keys by name (credential) and operator switches",
    "core/tools/api/src/paths.rs": "HOME for ~ expansion",
    "core/protocol/src/export.rs": "schema generator (build tool)",
    "products/cli/src/main.rs": "CLI entry point",
    "products/cli/src/skill_cmd.rs": "CLI entry point",
    "products/cli/src/service_cmd.rs": "JEEVES_PORT for the unit and HOME for where the supervisor looks: the host's, not a tenant's",
    "products/cli/eval-driver/src/lib.rs": "eval harness",
}


def main() -> int:
    bad = []
    sources = [p for root in workspace_source_roots(ROOT) for p in root.rglob("*.rs")]
    for path in sorted(sources):
        rel = str(path.relative_to(ROOT))
        if rel.startswith("core/config/") or "test" in path.name:
            continue
        text = path.read_text(encoding="utf-8")
        text = text.split("#[cfg(test)]", 1)[0]
        for n, line in enumerate(text.splitlines(), 1):
            if line.lstrip().startswith("//") or not READ.search(line):
                continue
            if rel not in HOST:
                bad.append(f"{rel}:{n}: {line.strip()}")
    if bad:
        print(
            "environment read outside jeeves-config; read it into Settings at boot, "
            "or list the file in scripts/check_env_reads.py as host-level:\n  " + "\n  ".join(bad)
        )
        return 1
    print(f"✓ environment reads: only jeeves-config and {len(HOST)} host-level files")
    return 0


if __name__ == "__main__":
    sys.exit(main())
