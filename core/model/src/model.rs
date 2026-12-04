use crate::{Resolved, catalog::Catalog};
use anyhow::{Context, Result, ensure};
use jeeves_config::{
    Settings,
    models::{ModelOrigin, SecretStore, apply_profile, find, read_models},
};
use std::path::Path;
use std::sync::Arc;
/// Breaker state for every chain this process builds, so a target that keeps failing is
/// skipped by the next turns too (see `crate::fallback`).
static BREAKERS: std::sync::LazyLock<crate::fallback::Breakers> =
    std::sync::LazyLock::new(Default::default);

/// The turn's main model wrapped in the person's fallback chain (`model-routes.json`
/// `fallback`). `meter` wraps each target on its own, so usage lands under the provider and
/// model that actually answered. With no backups configured this is just the metered primary.
pub fn with_fallback(
    catalog: &Catalog,
    max_tokens: i32,
    primary: &Resolved,
    backups: Vec<(String, Resolved, bool)>,
    meter: impl Fn(&Resolved) -> Resolved,
) -> Resolved {
    let metered = meter(primary);
    if backups.is_empty() {
        return metered;
    }
    let target =
        |label: String, resolved: &Resolved, client, rescue_only| crate::fallback::Target {
            label,
            client,
            model: resolved.model.clone(),
            small_model: resolved.small_model.clone(),
            vision: resolved.vision,
            max_output_tokens: Some(catalog.output_ceiling(
                &resolved.provider_id,
                &resolved.model,
                max_tokens,
            )),
            rescue_only,
        };
    let chain = crate::fallback::Fallback::new(
        target(
            primary.provider_id.clone(),
            primary,
            metered.client.clone(),
            false,
        ),
        backups
            .iter()
            .map(|(label, resolved, rescue)| {
                target(label.clone(), resolved, meter(resolved).client, *rescue)
            })
            .collect(),
    )
    .with_breakers(BREAKERS.clone());
    Resolved {
        client: Arc::new(crate::meter::Grouped(Arc::new(chain))),
        ..metered
    }
}

pub struct LocalProfile {
    pub resolved: Resolved,
    pub settings: Settings,
    pub ceiling: i32,
    pub route: String,
}

impl LocalProfile {
    pub fn open(home: &Path, profile: &str, domain: &str) -> Result<Self> {
        let settings = Settings::load_for(home).context("could not read scoped settings")?;
        Self::from_catalog(home, profile, domain, settings)
    }

    /// Resolve a credential and endpoint from the owner's catalog for an independently configured scope.
    pub fn from_catalog(
        home: &Path,
        profile: &str,
        domain: &str,
        mut settings: Settings,
    ) -> Result<Self> {
        let models = read_models(home)?;
        let profile = find(&models, profile).context("unknown Engine model profile")?;
        ensure!(
            profile.origin == ModelOrigin::Byok,
            "standalone execution requires a user-owned model profile"
        );
        apply_profile(profile, home, &mut SecretStore::auto(), &mut settings);
        settings.validate().map_err(anyhow::Error::msg)?;
        let catalog = Catalog::load(home);
        let entry = catalog
            .lookup(&profile.provider)
            .context("unknown provider")?;
        let resolved =
            crate::resolve_single_attempt(&settings, &catalog).map_err(anyhow::Error::msg)?;
        let route = jeeves_kernel::workflow::digest(&[
            domain,
            &serde_json::to_string(profile)?,
            &serde_json::to_string(&entry.wire)?,
            &resolved.model,
            settings
                .base_url
                .as_deref()
                .or(entry.base_url.as_deref())
                .unwrap_or(""),
        ]);
        let ceiling =
            catalog.output_ceiling(&resolved.provider_id, &resolved.model, settings.max_tokens);
        Ok(Self {
            resolved,
            settings,
            ceiling,
            route,
        })
    }
}
