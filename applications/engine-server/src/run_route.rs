//! Thin persistence adapter for provider-owned run-route bindings.

use crate::Server;
use anyhow::{Context, Result, ensure};
use jeeves_provider::Resolved;

pub(crate) async fn load_json(server: &Server, run: Option<&str>) -> Result<Option<String>> {
    let Some(run) = run else {
        return Ok(None);
    };
    let row = jeeves_state::runs::load_binding(&server.engine.pool, run).await?;
    row.map(|body| {
        body.context("This older task has no model route record. Explicitly resume to authorize the current route.")
    })
    .transpose()
}

pub(crate) fn resolve_json(server: &Server, json: &str, active: &Resolved) -> Result<Resolved> {
    resolve(server, json, active)
}

fn resolve(server: &Server, json: &str, active: &Resolved) -> Result<Resolved> {
    jeeves_provider::run_routes::resolve_json(&server.host, json, active)
        .map_err(anyhow::Error::msg)
}

pub(crate) fn capture_json(
    server: &Server,
    primary: &Resolved,
    profile: Option<String>,
) -> Result<String> {
    jeeves_provider::run_routes::capture_json(&server.host, primary, profile)
        .map_err(anyhow::Error::msg)
}

pub(crate) async fn store_json(server: &Server, run: &str, bytes: &str) -> Result<bool> {
    Ok(jeeves_state::runs::store_binding(&server.engine.pool, run, bytes).await?)
}

pub(crate) async fn pin(
    server: &Server,
    run: &str,
    primary: &Resolved,
    profile: Option<String>,
) -> Result<()> {
    let bytes = jeeves_provider::run_routes::pin_json(&server.host, primary, profile)
        .map_err(anyhow::Error::msg)?;
    let changed = store_json(server, run, &bytes).await?;
    ensure!(changed, "Task model route changed during admission");
    Ok(())
}

pub(crate) async fn backups(
    server: &Server,
    run: Option<&str>,
    primary: &Resolved,
) -> Result<Vec<(String, Resolved, bool)>> {
    let json = load_json(server, run).await?;
    jeeves_provider::run_routes::backups_json(&server.host, json.as_deref(), primary)
        .map_err(anyhow::Error::msg)
}
