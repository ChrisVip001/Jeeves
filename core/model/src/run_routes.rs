//! Persisted model-route bindings for a task run.
//!
//! A run restores the model that received its input, with only still-authorized backups. The
//! fingerprint is computed from the profile descriptor and transport identity, so switching an
//! endpoint or editing a profile is visible before a resumed turn sends a request.

use jeeves_config::models as cfg;
use serde::{Deserialize, Serialize};

use crate::{
    Resolved,
    routing::{RoutingHost, fallback_targets, resolve_profile},
};

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Target {
    profile: Option<String>,
    fingerprint: String,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Binding {
    version: Version,
    primary: Target,
    backups: Vec<(Target, bool)>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Version {
    #[serde(rename = "1")]
    V1,
}

fn capture(
    host: &impl RoutingHost,
    model: &Resolved,
    profile: Option<String>,
) -> Result<Target, String> {
    let models = host.models_snapshot();
    let descriptor = profile
        .as_deref()
        .and_then(|id| cfg::find(&models, id))
        .map(serde_json::to_string)
        .transpose()
        .map_err(|error| error.to_string())?;
    let route = model.client.continuation_route(&model.model);
    let fingerprint = jeeves_kernel::workflow::digest(&[
        "run-model-route-v2",
        host.settings()
            .behavior
            .as_ref()
            .map_or("embedded", |b| b.revision.as_str()),
        host.capability_revision(),
        &model.provider_id,
        &model.model,
        &model.small_model,
        route.as_deref().unwrap_or("embedded"),
        descriptor.as_deref().unwrap_or(""),
    ]);
    Ok(Target {
        profile,
        fingerprint,
    })
}

fn parse(json: &str) -> Result<Binding, String> {
    serde_json::from_str(json)
        .map_err(|error| format!("Unsupported or damaged model route binding: {error}"))
}

pub fn resolve_json(
    host: &impl RoutingHost,
    json: &str,
    active: &Resolved,
) -> Result<Resolved, String> {
    let binding = parse(json)?;
    let current_profile: Option<String> = host.models_snapshot().active;
    if binding.primary.profile == current_profile
        && capture(host, active, current_profile)? == binding.primary
    {
        return Ok(active.clone());
    }
    let original = match binding.primary.profile.as_deref() {
        Some(id) => resolve_profile(host, id)
            .map_err(|error| format!("Original model route is unavailable: {error}"))?,
        None => active.clone(),
    };
    if capture(host, &original, binding.primary.profile.clone())? != binding.primary {
        return Err(
            "The task's model route changed. Restore the reviewed profile and endpoint before resuming."
                .to_string(),
        );
    }
    Ok(original)
}

pub fn capture_json(
    host: &impl RoutingHost,
    primary: &Resolved,
    profile: Option<String>,
) -> Result<String, String> {
    let snapshot = Binding {
        version: Version::V1,
        primary: capture(host, primary, profile)?,
        backups: Vec::new(),
    };
    serde_json::to_string(&snapshot).map_err(|error| error.to_string())
}

pub fn pin_json(
    host: &impl RoutingHost,
    primary: &Resolved,
    profile: Option<String>,
) -> Result<String, String> {
    let mut backups = Vec::new();
    for (id, model, rescue) in fallback_targets(host, primary) {
        backups.push((capture(host, &model, Some(id))?, rescue));
    }
    let snapshot = Binding {
        version: Version::V1,
        primary: capture(host, primary, profile)?,
        backups,
    };
    serde_json::to_string(&snapshot).map_err(|error| error.to_string())
}

pub fn backups_json(
    host: &impl RoutingHost,
    json: Option<&str>,
    primary: &Resolved,
) -> Result<Vec<(String, Resolved, bool)>, String> {
    let current = fallback_targets(host, primary);
    let Some(json) = json else {
        return Ok(current);
    };
    let Binding { backups, .. } = parse(json)?;
    let mut eligible = Vec::new();
    for (id, model, rescue) in current {
        let target = capture(host, &model, Some(id.clone()))?;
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
