//! A task restores the model route that received its input, with only still-authorized backups.
use crate::Server;
use anyhow::{Context, Result, ensure};
use jeeves_provider::Resolved;
use serde::{Deserialize, Serialize};

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Target {
    profile: Option<String>,
    fingerprint: String,
}

impl Target {
    fn capture(server: &Server, model: &Resolved, profile: Option<String>) -> Result<Self> {
        let models = server.host.models.read().expect("models lock");
        let descriptor = profile
            .as_deref()
            .and_then(|id| jeeves_config::models::find(&models, id))
            .map(serde_json::to_string)
            .transpose()?;
        let route = model.client.continuation_route(&model.model);
        let fingerprint = jeeves_engine::workflow::digest(&[
            "run-model-route-v1",
            &model.provider_id,
            &model.model,
            &model.small_model,
            route.as_deref().unwrap_or("embedded"),
            descriptor.as_deref().unwrap_or(""),
        ]);
        Ok(Self {
            profile,
            fingerprint,
        })
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Binding {
    version: Version,
    primary: Target,
    backups: Vec<(Target, bool)>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Version {
    #[serde(rename = "1")]
    V1,
}

impl Binding {
    pub(crate) fn resolve(&self, server: &Server, active: &Resolved) -> Result<Resolved> {
        let primary = &self.primary;
        let current_profile = server
            .host
            .models
            .read()
            .expect("models lock")
            .active
            .clone();
        if primary.profile == current_profile
            && Target::capture(server, active, current_profile)? == *primary
        {
            return Ok(active.clone());
        }
        let original = match primary.profile.as_deref() {
            Some(id) => server
                .resolved_profile(id)
                .map_err(|error| anyhow::anyhow!("Original model route is unavailable: {error}"))?,
            None => active.clone(),
        };
        ensure!(
            Target::capture(server, &original, primary.profile.clone())? == *primary,
            "The task's model route changed. Restore the reviewed profile and endpoint before resuming."
        );
        Ok(original)
    }
}

pub(crate) async fn load(server: &Server, run: Option<&str>) -> Result<Option<Binding>> {
    let Some(run) = run else { return Ok(None) };
    let row: Option<Option<String>> =
        sqlx::query_scalar("SELECT binding FROM run_model_routes WHERE run_id=?")
            .bind(run)
            .fetch_optional(&server.engine.pool)
            .await?;
    row.map(|body| {
        let body=body.context("This older task has no model route record. Explicitly resume to authorize the current route.")?;
        serde_json::from_str(&body).context("Unsupported or damaged model route binding")
    }).transpose()
}

pub(crate) async fn restore(
    server: &Server,
    row: &jeeves_state::CheckpointRow,
    active: &Resolved,
) -> Result<Resolved> {
    if let Some(binding) = load(server, row.run_id.as_deref()).await? {
        return binding.resolve(server, active);
    }
    if let Some(run) = row.run_id.as_deref()
        && row.start_input_json.is_none()
    {
        let profile = server
            .host
            .models
            .read()
            .expect("models lock")
            .active
            .clone();
        pin(server, run, active, profile).await?;
    }
    Ok(active.clone())
}

pub(crate) async fn pin(
    server: &Server,
    run: &str,
    primary: &Resolved,
    profile: Option<String>,
) -> Result<()> {
    let mut backups = Vec::new();
    for (id, model, rescue) in server.fallback_targets(primary) {
        backups.push((Target::capture(server, &model, Some(id))?, rescue));
    }
    let snapshot = Binding {
        version: Version::V1,
        primary: Target::capture(server, primary, profile)?,
        backups,
    };
    let bytes = serde_json::to_string(&snapshot)?;
    let changed=sqlx::query("INSERT INTO run_model_routes(run_id,binding) VALUES(?,?)
        ON CONFLICT(run_id) DO UPDATE SET binding=excluded.binding WHERE run_model_routes.binding=excluded.binding")
        .bind(run).bind(bytes).execute(&server.engine.pool).await?;
    ensure!(
        changed.rows_affected() == 1,
        "Task model route changed during admission"
    );
    Ok(())
}

pub(crate) async fn backups(
    server: &Server,
    run: Option<&str>,
    primary: &Resolved,
) -> Result<Vec<(String, Resolved, bool)>> {
    let current = server.fallback_targets(primary);
    let Some(Binding { backups, .. }) = load(server, run).await? else {
        return Ok(current);
    };
    let mut eligible = Vec::new();
    for (id, model, rescue) in current {
        let target = Target::capture(server, &model, Some(id.clone()))?;
        if backups
            .iter()
            .any(|(old, restricted)| old == &target && (!restricted || rescue))
        {
            eligible.push((id, model, rescue));
        } else {
            eprintln!(
                "(jeeves) skipped backup model route {id}: absent or restricted at task admission"
            );
        }
    }
    Ok(eligible)
}
