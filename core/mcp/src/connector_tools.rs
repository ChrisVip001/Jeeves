//! Human-owned MCP tool switches. Effects always come from the connection manifest.

use jeeves_protocol::{ConnectorToolView, ConnectorToolsResponse, ConnectorToolsSetParams};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use crate::config::ServerSpec;

/// The narrow host view needed to list and edit MCP tool switches.
pub trait ConnectorToolHost {
    fn home(&self) -> PathBuf;
    fn config_paths(&self, home: &Path) -> Vec<PathBuf>;
    fn remote_tool_names(&self, name: &str) -> Vec<String>;
    fn refresh<'a>(
        &'a self,
        home: &'a Path,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>>;
    fn invalidate_capabilities(&self);
}

fn tools(
    spec: &ServerSpec,
    root: &Path,
    remote: &[String],
) -> Result<Vec<ConnectorToolView>, String> {
    let rules = spec
        .effective_manifest(root)?
        .map(|m| m.tools)
        .unwrap_or_default();
    let mut rows = BTreeMap::new();
    for name in remote.iter().chain(rules.keys()) {
        let rule = rules.get(name);
        rows.insert(
            name,
            ConnectorToolView {
                name: name.clone(),
                effect: rule.map_or_default(|r| r.effect),
                disabled: rule.is_some_and(|r| r.disabled),
            },
        );
    }
    Ok(rows.into_values().collect())
}

pub async fn connector_tools<H: ConnectorToolHost>(
    host: &H,
    id: &str,
) -> Result<ConnectorToolsResponse, String> {
    let name = id
        .strip_prefix("mcp:")
        .ok_or("expected an MCP capability id")?;
    let home = host.home();
    host.refresh(&home).await;
    let remote = host.remote_tool_names(name);
    let inventory = crate::config::Inventory::read(&host.config_paths(&home));
    if let Some(entry) = inventory
        .servers
        .iter()
        .find(|entry| entry.spec.name == name)
    {
        return Ok(ConnectorToolsResponse {
            tools: tools(&entry.spec, entry.root(), &remote)?,
            editable: entry.source == home.join("mcp.json"),
        });
    }
    if let Some((_, error)) = inventory.diagnostics.into_iter().next() {
        return Err(error);
    }
    Err("MCP connector no longer configured".into())
}

pub async fn set_connector_tool<H: ConnectorToolHost>(
    host: &H,
    p: ConnectorToolsSetParams,
) -> Result<ConnectorToolsResponse, String> {
    let name =
        p.id.strip_prefix("mcp:")
            .ok_or("expected an MCP capability id")?;
    let home = host.home();
    let remote = host.remote_tool_names(name);
    crate::config::edit(&home, |cfg| {
        let spec = cfg
            .servers
            .iter_mut()
            .find(|s| s.name == name)
            .ok_or("only user connections can be edited")?;
        if !tools(spec, &home, &remote)?
            .iter()
            .any(|r| r.name == p.tool)
        {
            return Err("unknown connector tool".into());
        }
        let declared = spec.manifest.as_ref().map(|s| s.load(&home)).transpose()?;
        let default_disabled = declared
            .as_ref()
            .and_then(|m| m.tools.get(&p.tool))
            .is_some_and(|r| r.disabled);
        if p.disabled == default_disabled {
            spec.tool_switches.remove(&p.tool);
        } else {
            spec.tool_switches.insert(p.tool.clone(), !p.disabled);
        }
        spec.effective_manifest(&home)?;
        Ok(())
    })?;
    host.invalidate_capabilities();
    eprintln!("(jeeves) connector tool switch saved for {name}; effective on the next turn");
    connector_tools(host, &p.id).await
}
