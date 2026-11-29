//! Thin host adapters for the provider-owned model administration and assistant-owned views.

use jeeves_config::models as cfg;
use jeeves_provider::models_admin::ModelAdminHost;
use std::sync::{Arc, RwLock};

pub(crate) type Models = Arc<RwLock<cfg::ModelsFile>>;
pub(crate) use jeeves_assistant::secrets::{Secrets, new_secrets};
#[cfg(test)]
pub(crate) use jeeves_protocol::{ModelRemoveParams, ModelRoutesSaveParams, ModelSaveParams};
#[cfg(test)]
pub(crate) use jeeves_provider::models_admin::{
    current_label, locked_remove_error, locked_save_error, provider_entry, views,
};

pub(crate) fn new_models(file: cfg::ModelsFile) -> Models {
    Arc::new(RwLock::new(file))
}

impl ModelAdminHost for crate::server::HostConfig {
    fn boot_settings(&self) -> &jeeves_config::Settings {
        &self.boot_settings
    }

    fn set_settings(&self, settings: jeeves_config::Settings) {
        self.set_settings_only(settings);
    }

    fn set_resolved(&self, resolved: Option<jeeves_provider::Resolved>) {
        self.set_resolved(resolved);
    }

    fn set_models(&self, file: cfg::ModelsFile) {
        *self
            .models
            .write()
            .expect("the models lock should not be poisoned") = file;
    }

    fn notify_capacity(&self) {
        self.notify_capacity();
    }
}

pub(crate) async fn schedule_list(
    engine: &crate::server::EngineHandles,
    host: &crate::server::HostConfig,
) -> jeeves_protocol::ScheduleListResponse {
    jeeves_assistant::admin::schedule_list(&engine.pool, &host.settings().home).await
}

pub(crate) async fn schedule_save(
    engine: &crate::server::EngineHandles,
    host: &crate::server::HostConfig,
    p: jeeves_protocol::ScheduleSaveParams,
) -> Result<jeeves_protocol::ScheduleChangeResponse, String> {
    jeeves_assistant::admin::schedule_save(&engine.pool, &host.settings().home, p).await
}

pub(crate) async fn schedule_remove(
    engine: &crate::server::EngineHandles,
    host: &crate::server::HostConfig,
    p: jeeves_protocol::ScheduleRemoveParams,
) -> Result<jeeves_protocol::ScheduleChangeResponse, String> {
    jeeves_assistant::admin::schedule_remove(&engine.pool, &host.settings().home, p).await
}

pub(crate) async fn approval_log(
    engine: &crate::server::EngineHandles,
) -> jeeves_protocol::ApprovalLogResponse {
    jeeves_assistant::admin::approval_log(&engine.approval_log).await
}

pub(crate) async fn usage_summary(
    engine: &crate::server::EngineHandles,
    p: jeeves_protocol::UsageSummaryParams,
) -> jeeves_protocol::UsageSummaryResponse {
    jeeves_assistant::admin::usage_summary(&engine.usage, p).await
}

pub(crate) fn model_profiles(
    host: &crate::server::HostConfig,
) -> jeeves_protocol::ModelProfilesResponse {
    jeeves_provider::models_admin::model_profiles(host)
}

pub(crate) fn model_save(
    _sessions: &crate::server::SessionControls,
    host: &crate::server::HostConfig,
    p: jeeves_protocol::ModelSaveParams,
) -> Result<jeeves_protocol::ModelSaveResponse, String> {
    jeeves_provider::models_admin::model_save(host, p)
}

pub(crate) fn model_remove(
    _sessions: &crate::server::SessionControls,
    host: &crate::server::HostConfig,
    p: jeeves_protocol::ModelRemoveParams,
) -> Result<jeeves_protocol::ModelRemoveResponse, String> {
    jeeves_provider::models_admin::model_remove(host, p)
}

pub(crate) fn model_routes(
    host: &crate::server::HostConfig,
) -> jeeves_protocol::ModelRoutesResponse {
    jeeves_provider::models_admin::model_routes(host)
}

pub(crate) fn model_routes_save(
    host: &crate::server::HostConfig,
    p: jeeves_protocol::ModelRoutesSaveParams,
) -> Result<jeeves_protocol::ModelRoutesResponse, String> {
    jeeves_provider::models_admin::model_routes_save(host, p)
}

#[cfg(test)]
#[path = "models_tests.rs"]
mod models_tests;
