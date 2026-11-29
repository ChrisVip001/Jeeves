//! Thin host adapter for MCP-owned connector settings.

pub use jeeves_mcp::connector_settings::{apply, register_native};

pub fn connector_settings(
    host: &crate::workbench::server::HostConfig,
) -> Result<jeeves_protocol::ConnectorSettingsResponse, String> {
    jeeves_mcp::connector_settings::settings(&host.settings().home)
}

pub async fn save_connector_settings(
    sessions: &crate::workbench::server::SessionControls,
    host: &crate::workbench::server::HostConfig,
    params: jeeves_protocol::ConnectorSettingsSaveParams,
) -> Result<jeeves_protocol::ConnectorSettingsResponse, String> {
    let lock = sessions.session_write_lock("connector-settings");
    let _guard = lock.lock().await;
    let result = jeeves_mcp::connector_settings::save(&host.settings().home, params)?;
    host.capabilities.invalidate();
    eprintln!("(jeeves) connector settings saved; effective in the next turn");
    Ok(result)
}
