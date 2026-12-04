//! Thin host adapter for the provider-owned model routing policy.

use jeeves_model::{Resolved, routing::RoutingHost};

pub use jeeves_model::routing::clean_tier;

impl RoutingHost for crate::server::HostConfig {
    fn settings(&self) -> jeeves_config::Settings {
        self.settings()
    }

    fn capability_revision(&self) -> &str {
        &self.packs.revision
    }

    fn models_snapshot(&self) -> jeeves_config::models::ModelsFile {
        self.models
            .read()
            .expect("the models lock should not be poisoned")
            .clone()
    }

    fn catalog(&self) -> &std::sync::Arc<jeeves_model::catalog::Catalog> {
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
    pub fn resolved_for_line(
        &self,
        base: Resolved,
        line: &str,
    ) -> (Resolved, Option<String>, Option<String>) {
        jeeves_model::routing::resolved_for_line(&self.host, base, line)
    }

    pub async fn resolved_for_turn(
        &self,
        base: Resolved,
        classifier: &Resolved,
        message: &str,
        tier: Option<&str>,
    ) -> (Resolved, Option<String>, Option<String>) {
        jeeves_model::routing::resolved_for_turn(&self.host, base, classifier, message, tier).await
    }

    pub fn fallback_targets(&self, current: &Resolved) -> Vec<(String, Resolved, bool)> {
        jeeves_model::routing::fallback_targets(&self.host, current)
    }

    pub fn resolved_profile(&self, profile_id: &str) -> Result<Resolved, String> {
        jeeves_model::routing::resolve_profile(&self.host, profile_id)
    }
}
