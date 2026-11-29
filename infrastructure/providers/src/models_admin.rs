//! Runtime management of model profiles and routing tables.
//!
//! Storage and credentials live in `jeeves-config`; this module validates edits, applies the active
//! profile to live settings and re-resolves the provider. Only a human can call these methods: the
//! model has no matching tool and cannot reach a credential.

use crate::{Resolved, resolve_with, routing::RoutingHost};
use jeeves_config::{
    Settings, models as cfg,
    routes::{RouteFile, RouteMode, TIERS, load_routes, save_routes},
};
use jeeves_protocol::{
    ModelProfileView, ModelProfilesResponse, ModelRemoveParams, ModelRemoveResponse,
    ModelRoutesResponse, ModelRoutesSaveParams, ModelSaveParams, ModelSaveResponse,
};

/// Host state a model edit may change. The app-server supplies this slice; no SQLite handle or
/// running turn is visible here.
pub trait ModelAdminHost: RoutingHost {
    fn boot_settings(&self) -> &Settings;
    fn set_settings(&self, settings: Settings);
    fn set_resolved(&self, resolved: Option<Resolved>);
    fn set_models(&self, file: cfg::ModelsFile);
    fn notify_capacity(&self);
}

pub fn views(file: &cfg::ModelsFile) -> Vec<ModelProfileView> {
    let active = file.active.as_deref();
    file.profiles
        .iter()
        .map(|p| ModelProfileView {
            id: p.id.clone(),
            provider: p.provider.clone(),
            model: p.model.clone(),
            small_model: p.small_model.clone(),
            base_url: p.base_url.clone(),
            key_source: p.key_source.clone(),
            vision: p.vision,
            capabilities: p.capabilities.clone(),
            active: active == Some(p.id.as_str()),
            origin: match p.origin {
                cfg::ModelOrigin::Platform => "platform".to_string(),
                cfg::ModelOrigin::Byok => "byok".to_string(),
                cfg::ModelOrigin::Local => "local".to_string(),
            },
            line: p.line.as_str().to_string(),
        })
        .collect()
}

fn routes_view(file: &RouteFile) -> ModelRoutesResponse {
    ModelRoutesResponse {
        mode: match file.mode {
            RouteMode::Fixed => "fixed",
            RouteMode::Auto => "auto",
        }
        .to_string(),
        routes: TIERS
            .iter()
            .map(|tier| jeeves_protocol::TierRoute {
                tier: (*tier).to_string(),
                profile_id: file.routes.get(*tier).cloned(),
            })
            .collect(),
    }
}

pub fn current_label(settings: &Settings) -> Option<String> {
    let provider = &settings.provider;
    if provider.is_empty() {
        return None;
    }
    Some(match settings.model.as_deref() {
        Some(model) => format!("{provider} / {model}"),
        None => provider.to_string(),
    })
}

fn pick(incoming: Option<String>, existing: Option<String>) -> Option<String> {
    match incoming {
        Some(value) if value.trim().is_empty() => None,
        Some(value) => Some(value),
        None => existing,
    }
}

pub fn locked_save_error(
    existing: Option<&cfg::ModelProfile>,
    p: &ModelSaveParams,
) -> Option<String> {
    let platform = existing?;
    if platform.origin != cfg::ModelOrigin::Platform {
        return None;
    }
    let attempted_change = p.provider.is_some()
        || p.model.is_some()
        || p.small_model.is_some()
        || p.base_url.is_some()
        || p.key_env.is_some()
        || p.api_key.is_some()
        || p.vision.is_some()
        || p.capabilities.is_some();
    attempted_change.then(|| {
        format!(
            "'{}' is a platform-provided model; its provider, model and credentials are locked. Use model/use to switch to it, or add your own model.",
            platform.id
        )
    })
}

pub fn locked_remove_error(profile: &cfg::ModelProfile) -> Option<String> {
    (profile.origin == cfg::ModelOrigin::Platform).then(|| {
        format!(
            "'{}' is a platform-provided model and cannot be removed. You can add your own model and switch to it, but the platform model stays available.",
            profile.id
        )
    })
}

pub fn provider_entry<'a>(
    catalog: &'a crate::catalog::Catalog,
    provider: &str,
) -> Result<&'a crate::catalog::CatalogEntry, String> {
    catalog.lookup(provider).ok_or_else(|| format!(
        "unknown provider '{provider}'. Select a supported wire provider ({}) for a custom endpoint, or define the provider in models-catalog.json.",
        catalog.ids().join(", ")
    ))
}

pub fn model_profiles(host: &impl ModelAdminHost) -> ModelProfilesResponse {
    let file = host.models_snapshot();
    ModelProfilesResponse {
        active_id: file.active.clone(),
        profiles: views(&file),
    }
}

fn read_models_for_edit(
    host: &impl ModelAdminHost,
    home: &std::path::Path,
) -> Result<(cfg::ModelsFile, Option<String>), String> {
    let mut file =
        cfg::read_models(home).map_err(|e| format!("could not read models.json: {e}"))?;
    let recovery = cfg::recover_change(
        home,
        &mut file,
        &mut host.secrets().lock().expect("secrets lock"),
    );
    if !matches!(recovery, Ok(None)) {
        host.set_models(file.clone());
        reapply(host, &file);
    }
    Ok((file, recovery?))
}

pub fn model_save(
    host: &impl ModelAdminHost,
    p: ModelSaveParams,
) -> Result<ModelSaveResponse, String> {
    let id = p.id.trim().to_string();
    if id.is_empty() {
        return Err(
            "id must not be empty (give it a short name, e.g. ds, acme-openai)".to_string(),
        );
    }

    let home = host.settings().home;
    let (mut file, _) = read_models_for_edit(host, &home)?;
    let existing = cfg::find(&file, &id).cloned();

    if let Some(error) = locked_save_error(existing.as_ref(), &p) {
        return Err(error);
    }

    let provider = match (p.provider.as_deref(), existing.as_ref()) {
        (Some(v), _) => v.trim().to_string(),
        (None, Some(e)) => e.provider.clone(),
        (None, None) => {
            return Err(format!(
                "the first configuration of '{id}' needs a provider (model/list has each provider's id)"
            ));
        }
    };
    let entry = provider_entry(host.catalog(), &provider)?;
    let model = match p.model.as_deref() {
        Some(value) if value.trim().is_empty() => entry.model.as_str(),
        Some(value) => value,
        None => existing
            .as_ref()
            .and_then(|profile| profile.model.as_deref())
            .unwrap_or(&entry.model),
    };
    let capabilities = p.capabilities.as_ref().or_else(|| {
        existing
            .as_ref()
            .and_then(|profile| profile.capabilities.as_ref())
    });
    crate::capabilities::validate(capabilities, entry.wire, model)?;

    let key = p
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let env = p
        .key_env
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let existing_fields = existing.unwrap_or(cfg::ModelProfile {
        id: id.clone(),
        provider: provider.clone(),
        model: None,
        small_model: None,
        base_url: None,
        key_source: None,
        credential_slot: Default::default(),
        vision: None,
        capabilities: None,
        origin: cfg::ModelOrigin::default(),
        line: cfg::ModelLine::language(),
    });
    let profile = cfg::ModelProfile {
        id: id.clone(),
        provider,
        model: pick(p.model, existing_fields.model),
        small_model: pick(p.small_model, existing_fields.small_model),
        base_url: pick(p.base_url, existing_fields.base_url),
        key_source: env
            .map(|var| format!("env:{var}"))
            .or(existing_fields.key_source),
        credential_slot: if env.is_some() {
            Default::default()
        } else {
            existing_fields.credential_slot
        },
        vision: p.vision.or(existing_fields.vision),
        capabilities: p.capabilities.or(existing_fields.capabilities),
        origin: existing_fields.origin,
        line: existing_fields.line,
    };
    let key_stored_in = cfg::save_profile(
        &home,
        &mut file,
        &mut host.secrets().lock().expect("secrets lock"),
        profile,
        key,
        p.make_active.unwrap_or(true),
    )?;
    let active = file.active.as_deref() == Some(id.as_str());
    let active_id = file.active.clone();
    host.set_models(file);
    let current = reapply(host, &host.models_snapshot());

    Ok(ModelSaveResponse {
        id,
        active,
        active_id,
        key_stored_in,
        current,
    })
}

pub fn model_remove(
    host: &impl ModelAdminHost,
    p: ModelRemoveParams,
) -> Result<ModelRemoveResponse, String> {
    let home = host.settings().home;
    let (mut file, finished) = read_models_for_edit(host, &home)?;
    let removed = if let Some(profile) = cfg::find(&file, &p.id) {
        if let Some(error) = locked_remove_error(profile) {
            return Err(error);
        }
        let result = cfg::remove_profile(
            &home,
            &mut file,
            &mut host.secrets().lock().expect("secrets lock"),
            &p.id,
        );
        host.set_models(file.clone());
        reapply(host, &file);
        result?
    } else {
        finished.as_deref() == Some(&p.id)
    };
    Ok(ModelRemoveResponse {
        removed,
        active_id: host.models_snapshot().active,
    })
}

pub fn model_routes(host: &impl ModelAdminHost) -> ModelRoutesResponse {
    routes_view(&load_routes(&host.settings().home))
}

pub fn model_routes_save(
    host: &impl ModelAdminHost,
    p: ModelRoutesSaveParams,
) -> Result<ModelRoutesResponse, String> {
    let mode = match p.mode.trim() {
        "fixed" => RouteMode::Fixed,
        "auto" => RouteMode::Auto,
        other => return Err(format!("mode must be fixed or auto — got '{other}'")),
    };
    let known: Vec<String> = host
        .models_snapshot()
        .profiles
        .iter()
        .map(|profile| profile.id.clone())
        .collect();
    let mut routes = std::collections::HashMap::new();
    for entry in p.routes {
        let tier = entry.tier.trim();
        if !TIERS.contains(&tier) {
            return Err(format!(
                "the tier must be one of {} — got '{tier}'",
                TIERS.join(" / ")
            ));
        }
        let Some(id) = entry
            .profile_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
        else {
            continue;
        };
        if !known.iter().any(|known| known == id) {
            return Err(format!(
                "the routing table references '{id}', which does not exist — configure that profile before attaching it to a tier"
            ));
        }
        routes.insert(tier.to_string(), id.to_string());
    }
    let fallback = load_routes(&host.settings().home).fallback;
    let file = RouteFile {
        mode,
        routes,
        fallback,
    };
    save_routes(&host.settings().home, &file)
        .map_err(|e| format!("could not write model-routes.json: {e}"))?;
    Ok(routes_view(&file))
}

pub fn reapply(host: &impl ModelAdminHost, file: &cfg::ModelsFile) -> Option<String> {
    let mut settings = host.settings();
    {
        let home = settings.home.clone();
        let mut store = host
            .secrets()
            .lock()
            .expect("the secrets lock should not be poisoned");
        if let Some(profile) = cfg::active_profile(file) {
            cfg::apply_profile(profile, &home, &mut *store, &mut settings);
        } else {
            let boot = host.boot_settings();
            settings.provider.clone_from(&boot.provider);
            settings.model.clone_from(&boot.model);
            settings.small_model.clone_from(&boot.small_model);
            settings.base_url.clone_from(&boot.base_url);
            settings.api_key.clone_from(&boot.api_key);
            settings.vision = boot.vision;
            settings
                .model_capabilities
                .clone_from(&boot.model_capabilities);
        }
    }
    let resolved = match resolve_with(&settings, host.catalog()) {
        Ok(resolved) => Some(resolved),
        Err(reason) => {
            eprintln!(
                "(jeeves) after switching models nothing is configured yet; turn/* unavailable — {reason}"
            );
            None
        }
    };
    let label = current_label(&settings);
    host.set_settings(settings);
    host.set_resolved(resolved);
    host.notify_capacity();
    host.route_cache()
        .lock()
        .expect("the route-cache lock should not be poisoned")
        .clear();
    label
}
