//! Optional outbound connector adapters. The caller supplies the final execution fence.
use anyhow::{Context, Result, ensure};
use jeeves_protocol::ResponsibilityDelivery;
use std::path::Path;

pub(crate) struct Outbound {
    pub id: &'static str,
    pub label: &'static str,
    ready: fn(&Path) -> Result<bool>,
}

const CONNECTORS: &[Outbound] = &[Outbound {
    id: "feishu",
    label: "Feishu",
    ready: |home| {
        Ok(jeeves_infra::connectors::config::load(home)?
            .feishu
            .is_some_and(|c| c.live))
    },
}];

pub(crate) fn resolve(
    delivery: &ResponsibilityDelivery,
) -> Result<Option<(&'static Outbound, &str)>> {
    let (id, recipient) = match delivery {
        ResponsibilityDelivery::Connector {
            connector,
            recipient,
        } => (connector.as_str(), recipient.as_str()),
        ResponsibilityDelivery::Feishu { recipient } => ("feishu", recipient.as_str()),
        _ => return Ok(None),
    };
    ensure!(
        !recipient.trim().is_empty() && recipient.len() <= 256,
        "Select a valid recipient"
    );
    let connector = CONNECTORS
        .iter()
        .find(|adapter| adapter.id == id)
        .context("This outbound capability is unavailable")?;
    Ok(Some((connector, recipient)))
}

pub(crate) fn enabled(home: &Path) -> Vec<serde_json::Value> {
    CONNECTORS.iter().filter(|adapter|(adapter.ready)(home).unwrap_or(false)).map(|adapter|
        serde_json::json!({"kind":"connector","connector":adapter.id,"label":adapter.label,"reviewRequired":true})
    ).collect()
}
