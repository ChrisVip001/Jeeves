use jeeves_provider::{Resolved, catalog::Catalog};
use std::sync::Arc;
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
    let target = |label: String, resolved: &Resolved, client, rescue_only| {
        jeeves_provider::fallback::Target {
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
        }
    };
    let chain = jeeves_provider::fallback::Fallback::new(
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
    );
    Resolved {
        client: Arc::new(crate::meter::Grouped(Arc::new(chain))),
        ..metered
    }
}
