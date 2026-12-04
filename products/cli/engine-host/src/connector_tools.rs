//! Thin host adapter for MCP-owned tool switches.

use jeeves_mcp::connector_tools::ConnectorToolHost;
use std::path::{Path, PathBuf};

impl ConnectorToolHost for crate::server::HostConfig {
    fn home(&self) -> PathBuf {
        self.home()
    }

    fn config_paths(&self, home: &Path) -> Vec<PathBuf> {
        jeeves_mcp::live::config_paths(home)
    }

    fn remote_tool_names(&self, name: &str) -> Vec<String> {
        self.mcp.remote_tool_names(name)
    }

    fn refresh<'a>(
        &'a self,
        home: &'a Path,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            if self.settings().permits_network() {
                self.mcp.refresh(home).await;
            }
        })
    }

    fn invalidate_capabilities(&self) {
        self.capabilities.invalidate();
    }
}

pub async fn connector_tools(
    host: &crate::server::HostConfig,
    id: &str,
) -> Result<jeeves_protocol::ConnectorToolsResponse, String> {
    jeeves_mcp::connector_tools::connector_tools(host, id).await
}

pub async fn set_connector_tool(
    host: &crate::server::HostConfig,
    p: jeeves_protocol::ConnectorToolsSetParams,
) -> Result<jeeves_protocol::ConnectorToolsResponse, String> {
    jeeves_mcp::connector_tools::set_connector_tool(host, p).await
}
