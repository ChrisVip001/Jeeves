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

ROOT = pathlib.Path(__file__).resolve().parent.parent
READ = re.compile(r"env::var(?:_os|s)?\(\s*(\"[A-Z_]+\"|[a-z_.()]+)?")

# file -> what it reads and why that is the host's, not a tenant's.
HOST = {
    "applications/assistant/src/workbench/server/mcp_live.rs": "MCP hot rebuild: JEEVES_MCP_CONFIG operator-level extra config paths, same as jeeves-mcp",
    "applications/assistant/src/workbench/server/search_mcp.rs": "JEEVES_SEARCH_MCP: operator switch",
    "applications/assistant/src/workbench/interaction/tests/research_replay/live.rs": "opt-in test fixture uses a dedicated DeepSeek credential from the test process",
    "applications/assistant/src/hosts/browser/process.rs": "inherits the host environment for the browser child",
    "infrastructure/mcp/src/lib.rs": "JEEVES_MCP_CONFIG bundled packs; ${VAR} credentials by name",
    "infrastructure/mcp/src/capability.rs": "capability probes: JEEVES_MCP_CONFIG bundled packs; credentials looked up by name",
    "infrastructure/providers/src/routing.rs": "JEEVES_MODEL_ROUTE: operator override for unattended runs",
    "infrastructure/memory/src/skills.rs": "JEEVES_SKILL_DIRS: bundled skill packs",
    "applications/ops/src/client.rs": "JEEVES_WRITE / JEEVES_APPROVAL defaults for the dashboard child",
    "applications/ops/src/lib.rs": "JEEVES_PORT and JEEVES_OPS_TOKEN: the private Runtime listener",
    "applications/ops/src/gateways.rs": "JEEVES_GATEWAY_BIN: where the host finds the gateway script",
    "applications/ops/src/capabilities.rs": "JEEVES_MCP_CONFIG bundled packs",
    "applications/ops/src/webhooks.rs": "hook secrets by name (credential)",
    "applications/ops/src/api/files.rs": "HOME for the file picker's starting point",
    "infrastructure/connectors/src/config.rs": "connector secrets by name (credential)",
    "infrastructure/tools/src/exec.rs": "PATH to find the sandbox binary",
    "infrastructure/tools/src/web.rs": "search keys by name (credential) and operator switches",
    "infrastructure/tools/src/fs.rs": "HOME for ~ expansion",
    "protocol/src/export.rs": "schema generator (build tool)",
    "clients/cli/src/main.rs": "CLI entry point",
    "clients/cli/src/skill_cmd.rs": "CLI entry point",
    "clients/cli/src/service_cmd.rs": "JEEVES_PORT for the unit and HOME for where the supervisor looks: the host's, not a tenant's",
    "evaluation/runner/src/lib.rs": "eval harness",
}


def main() -> int:
    bad = []
    sources = [*ROOT.glob("engine/*/src/**/*.rs"), *ROOT.glob("infrastructure/*/src/**/*.rs"), *ROOT.glob("capabilities/*/src/**/*.rs"), *ROOT.glob("applications/*/src/**/*.rs"), *ROOT.glob("clients/cli/src/**/*.rs"), *ROOT.glob("evaluation/runner/src/**/*.rs"), *ROOT.glob("protocol/src/**/*.rs")]
    for path in sorted(sources):
        rel = str(path.relative_to(ROOT))
        if rel.startswith("infrastructure/config/") or "test" in path.name:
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
