//! Thin adapter from the workbench host to the MCP-owned capability probe.

use jeeves_mcp::capability::CapabilityHost;

pub use jeeves_mcp::capability::Cards;

impl CapabilityHost for crate::workbench::server::HostConfig {
    fn home(&self) -> std::path::PathBuf {
        self.settings().home
    }

    fn models_snapshot(&self) -> jeeves_config::models::ModelsFile {
        self.models
            .read()
            .expect("the models lock should not be poisoned")
            .clone()
    }

    fn capability_cards(&self) -> &Cards {
        &self.capabilities
    }

    fn connected_mcp(&self) -> Vec<String> {
        self.mcp.servers()
    }

    fn missing_scope_mcp(&self) -> Vec<String> {
        self.mcp.missing_scope()
    }
}

pub fn capability_list(
    host: &crate::workbench::server::HostConfig,
) -> jeeves_protocol::CapabilityListResponse {
    jeeves_mcp::capability::capability_list(host)
}

pub fn capability_probe(
    host: &crate::workbench::server::HostConfig,
    id: &str,
) -> Result<jeeves_protocol::CapabilityProbeResponse, String> {
    jeeves_mcp::capability::capability_probe(host, id)
}
