use crate::Server;
use anyhow::Result;
use jeeves_config::Settings;
use jeeves_protocol::{SettingsPatch, SettingsView};
use jeeves_provider::Resolved;
use jeeves_state::{Chat, Episodes, Facts};
use sqlx::sqlite::SqlitePool;
use std::sync::Arc;

impl Server {
    pub fn config_read(&self) -> jeeves_protocol::ConfigReadResponse {
        let _guard = self.host.models.read().expect("models lock");
        let settings = self.settings();
        let (patch, settings_file_error) = match jeeves_config::read_patch(&settings.home) {
            Ok(patch) => (patch, None),
            Err(e) => (
                SettingsPatch::default(),
                Some(format!("could not read settings.json: {e}")),
            ),
        };
        let defaults = self.host.startup_switches;
        let names = self.host.tools.names();
        let switches = [
            (
                "exec",
                defaults.exec,
                patch.exec_enabled,
                settings.exec_enabled,
                "run_command",
            ),
            (
                "write",
                defaults.write,
                patch.write_enabled,
                settings.write_enabled,
                "write_file",
            ),
            (
                "delegate",
                defaults.delegate,
                patch.delegate_enabled,
                settings.delegate_enabled,
                "delegate_task",
            ),
        ]
        .into_iter()
        .map(
            |(id, startup_default, saved, enabled, tool)| jeeves_protocol::RuntimeSwitch {
                id: id.into(),
                startup_default,
                saved,
                enabled,
                registered: names.contains(&tool),
            },
        )
        .collect();
        jeeves_protocol::ConfigReadResponse {
            config: settings.view(),
            switches,
            settings_file_error,
        }
    }

    /// The state-db connection pool (the scheduler's state goes into this same db — one dataset, no separate store). Clone is cheap.
    pub fn state_pool(&self) -> SqlitePool {
        self.engine.pool.clone()
    }

    /// The notifier (M3a). Used by the scheduler for job-completion delivery; None when unconfigured.
    pub fn notifier(&self) -> Option<Arc<dyn jeeves_tools::notify::Notifier>> {
        self.host.notifier.clone()
    }

    /// A snapshot of the current settings. The copy you get can be used for any length of time —
    /// concurrent writes only affect the next turn.
    pub fn settings(&self) -> Settings {
        self.host.settings()
    }

    pub fn facts(&self) -> &Facts {
        &self.engine.facts
    }

    pub fn episodes(&self) -> &Episodes {
        &self.engine.episodes
    }

    pub fn chat(&self) -> &Chat {
        &self.engine.chat
    }

    /// This session's deferred-tool activation set, minted on first use.
    ///
    /// Shared with the turn's tool view (`session_view_with`) so `find_tools` in one turn and
    /// `schemas()` in the next read the same cell.
    pub fn activation_set(&self, session_id: &str) -> jeeves_tools::ActivationSet {
        let mut sets = match self.sessions.activations.lock() {
            Ok(sets) => sets,
            Err(poisoned) => poisoned.into_inner(),
        };
        sets.entry(session_id.to_string())
            .or_insert_with(|| Arc::new(std::sync::Mutex::new(Default::default())))
            .clone()
    }

    /// A snapshot of the current provider resolution (None when no key is configured).
    pub fn resolved(&self) -> Option<Resolved> {
        self.host
            .resolved
            .read()
            .expect("the resolved lock should not be poisoned")
            .clone()
    }

    /// Replace the live settings; waiting turns re-check the concurrency cap.
    pub fn set_settings(&self, settings: Settings) {
        self.host.settings.replace(settings);
    }

    /// The home directory, without copying the rest of the settings.
    pub fn home(&self) -> std::path::PathBuf {
        self.host.home()
    }

    pub fn set_resolved(&self, resolved: Option<Resolved>) {
        self.host.set_resolved(resolved);
    }

    /// Inject a provider resolution. The injection point for eval and tests: the normal path goes
    /// through `jeeves_provider::resolve` (env vars supply the key); eval needs a scripted model to
    /// pin harness behavior offline and deterministically — that is when one is plugged in from outside.
    pub fn install_provider(&self, resolved: Resolved) {
        self.set_resolved(Some(resolved));
    }

    /// Restrict an embedded host's tool surface. This can only remove capabilities.
    pub fn restrict_tools(&mut self, allowed: &[&str]) {
        let names: Vec<String> = self
            .host
            .tools
            .names()
            .into_iter()
            .map(str::to_string)
            .collect();
        let mut tools = (*self.host.tools).clone();
        for name in names {
            if !allowed.contains(&name.as_str()) {
                tools = tools.without(&name);
            }
        }
        self.host.tools = Arc::new(tools);
    }

    /// The body of `config/write`: validate patch → accumulate and persist → apply → re-resolve provider.
    ///
    /// A validation failure returns an error with the reason and changes nothing — a patch is all-or-nothing;
    /// half a patch is worse than none.
    pub fn apply_config_patch(&self, patch: &SettingsPatch) -> Result<SettingsView, String> {
        validate_patch(patch)?;

        let _profiles = self.host.models.write().expect("models lock");
        let home = self.home();
        let mut saved = jeeves_config::read_patch(&home)
            .map_err(|e| format!("could not read settings.json: {e}"))?;
        saved.merge_newer(patch);
        jeeves_config::save_patch(&home, &saved)
            .map_err(|e| format!("could not write settings.json: {e}"))?;

        let mut settings = self.settings();
        jeeves_config::apply_patch(&saved, &mut settings);

        let resolved = match jeeves_provider::resolve_with(&settings, &self.host.catalog) {
            Ok(resolved) => Some(resolved),
            Err(reason) => {
                eprintln!(
                    "(jeeves) after config/write no model is configured; turn/* unavailable — {reason}"
                );
                None
            }
        };
        if patch.exec_allow.is_some() {
            *self
                .host
                .exec_allow
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = settings.exec_allow.clone();
        }
        self.set_settings(settings.clone());
        self.set_resolved(resolved);
        Ok(settings.view())
    }
}

/// This used to also check "the provider must exist" — now provider and models belong to
/// `<home>/models.json` (change them via `model/*`, validated in models.rs), so the patch
/// only carries runtime parameters and one bounds table is enough.
pub fn validate_patch(patch: &SettingsPatch) -> Result<(), String> {
    jeeves_config::validate_patch_values(patch)
}

impl Server {
    /// Shell-facing shorthands; the handlers themselves only take the slices they use.
    pub fn model_profiles(&self) -> jeeves_protocol::ModelProfilesResponse {
        crate::models::model_profiles(&self.host)
    }

    pub fn model_save(
        &self,
        p: jeeves_protocol::ModelSaveParams,
    ) -> Result<jeeves_protocol::ModelSaveResponse, String> {
        crate::models::model_save(&self.sessions, &self.host, p)
    }

    pub fn model_remove(
        &self,
        p: jeeves_protocol::ModelRemoveParams,
    ) -> Result<jeeves_protocol::ModelRemoveResponse, String> {
        crate::models::model_remove(&self.sessions, &self.host, p)
    }
}
