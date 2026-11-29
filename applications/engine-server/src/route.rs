//! Thin host adapter for the provider-owned model routing policy.

use jeeves_provider::{Resolved, routing::RoutingHost};

pub(crate) use jeeves_provider::routing::clean_tier;

impl RoutingHost for crate::server::HostConfig {
    fn settings(&self) -> jeeves_config::Settings {
        self.settings()
    }

    fn models_snapshot(&self) -> jeeves_config::models::ModelsFile {
        self.models
            .read()
            .expect("the models lock should not be poisoned")
            .clone()
    }

    fn catalog(&self) -> &std::sync::Arc<jeeves_provider::catalog::Catalog> {
        &self.catalog
    }

    fn secrets(&self) -> &std::sync::Arc<std::sync::Mutex<jeeves_config::models::SecretStore>> {
        &self.secrets
    }

    fn route_cache(
        &self,
    ) -> &std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, Resolved>>> {
        &self.route_cache
    }
}

impl crate::Server {
    pub(crate) fn resolved_for_line(
        &self,
        base: Resolved,
        line: &str,
    ) -> (Resolved, Option<String>, Option<String>) {
        jeeves_provider::routing::resolved_for_line(&self.host, base, line)
    }

    pub(crate) async fn resolved_for_turn(
        &self,
        base: Resolved,
        classifier: &Resolved,
        message: &str,
        tier: Option<&str>,
    ) -> (Resolved, Option<String>, Option<String>) {
        jeeves_provider::routing::resolved_for_turn(&self.host, base, classifier, message, tier)
            .await
    }

    pub(crate) fn fallback_targets(&self, current: &Resolved) -> Vec<(String, Resolved, bool)> {
        jeeves_provider::routing::fallback_targets(&self.host, current)
    }

    pub(crate) fn resolved_profile(&self, profile_id: &str) -> Result<Resolved, String> {
        jeeves_provider::routing::resolve_profile(&self.host, profile_id)
    }
}
