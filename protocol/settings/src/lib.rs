//! Stored configuration types shared with the generated protocol.
use serde::{Deserialize, Serialize};

/// The **read view** of config. Fields are deliberately complete and non-optional: reading it yields the full current state.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", ts(rename_all = "camelCase"))]
#[cfg_attr(feature = "schema", ts(export_to = "v2/"))]
pub struct SettingsView {
    pub provider: String,
    pub model: String,
    pub small_model: String,
    pub max_tokens: i32,
    /// Working-memory sliding window: only the last N turns go into the prompt.
    pub history_turns: i32,
    pub consolidate_every: i32,
    pub retrieval_top_k: i32,
    pub home: String,
}

/// The **write patch** for config. Pass only the fields to change; null means leave as-is.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", ts(rename_all = "camelCase"))]
#[cfg_attr(feature = "schema", ts(export_to = "v2/"))]
pub struct SettingsPatch {
    #[cfg_attr(feature = "schema", ts(optional = nullable))]
    pub max_tokens: Option<i32>,
    #[cfg_attr(feature = "schema", ts(optional = nullable))]
    pub history_turns: Option<i32>,
    #[cfg_attr(feature = "schema", ts(optional = nullable))]
    pub consolidate_every: Option<i32>,
    #[cfg_attr(feature = "schema", ts(optional = nullable))]
    pub retrieval_top_k: Option<i32>,
    /// Whole-table replacement of the allowlist (`JEEVES_EXEC_ALLOW`) — what "remember this command" writes.
    #[cfg_attr(feature = "schema", ts(optional = nullable))]
    pub exec_allow: Option<Vec<String>>,
    /// Whole-table replacement of the directories "remember this" accepted for **writes**
    /// (`write_file`/`edit` no longer ask inside them). Remembering a directory never widens the
    /// writable boundary — the containment check still runs first.
    #[cfg_attr(feature = "schema", ts(optional = nullable))]
    pub write_allow_dirs: Option<Vec<String>>,
    /// When true, a platform model's quota exhaustion (HTTP 429) or a network error may fall
    /// through to one of the person's own models for the same turn. Never switches on other
    /// errors. Human-only, default false.
    #[cfg_attr(feature = "schema", ts(optional = nullable))]
    pub model_auto_switch_to_byok: Option<bool>,
    /// The three capability switches (`JEEVES_EXEC` / `JEEVES_WRITE` / `JEEVES_DELEGATE`). A saved value
    /// overrides the environment, and takes effect on the next turn without a restart.
    #[cfg_attr(feature = "schema", ts(optional = nullable))]
    pub exec_enabled: Option<bool>,
    #[cfg_attr(feature = "schema", ts(optional = nullable))]
    pub write_enabled: Option<bool>,
    #[cfg_attr(feature = "schema", ts(optional = nullable))]
    pub delegate_enabled: Option<bool>,
}

impl SettingsPatch {
    /// Not a single field to change.
    ///
    /// Every field counts — an `exec_allow`-only patch that reported "empty" would make
    /// `save_patch` delete `settings.json`, i.e. throw away the very rule that was just
    /// remembered.
    pub fn is_empty(&self) -> bool {
        let p = self;
        p.max_tokens.is_none()
            && p.history_turns.is_none()
            && p.consolidate_every.is_none()
            && p.retrieval_top_k.is_none()
            && p.exec_allow.is_none()
            && p.write_allow_dirs.is_none()
            && p.model_auto_switch_to_byok.is_none()
            && p.exec_enabled.is_none()
            && p.write_enabled.is_none()
            && p.delegate_enabled.is_none()
    }

    /// Overwrite self with the non-null fields of `newer` — for accumulating patches:
    /// the saved patch is the foundation of the new one, not the other way around.
    pub fn merge_newer(&mut self, newer: &Self) {
        let p = newer;
        if p.max_tokens.is_some() {
            self.max_tokens = p.max_tokens;
        }
        if p.history_turns.is_some() {
            self.history_turns = p.history_turns;
        }
        if p.consolidate_every.is_some() {
            self.consolidate_every = p.consolidate_every;
        }
        if p.retrieval_top_k.is_some() {
            self.retrieval_top_k = p.retrieval_top_k;
        }
        if p.exec_allow.is_some() {
            self.exec_allow = p.exec_allow.clone();
        }
        if p.write_allow_dirs.is_some() {
            self.write_allow_dirs = p.write_allow_dirs.clone();
        }
        if p.model_auto_switch_to_byok.is_some() {
            self.model_auto_switch_to_byok = p.model_auto_switch_to_byok;
        }
        if p.exec_enabled.is_some() {
            self.exec_enabled = p.exec_enabled;
        }
        if p.write_enabled.is_some() {
            self.write_enabled = p.write_enabled;
        }
        if p.delegate_enabled.is_some() {
            self.delegate_enabled = p.delegate_enabled;
        }
    }
}

/// Explicit declarations for the profile's main model; absent fields retain defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "schema", ts(rename_all = "camelCase", export_to = "v2/"))]
pub struct ModelCapabilities {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", ts(optional = nullable))]
    pub tools: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", ts(optional = nullable))]
    pub context_window: Option<i32>,
    /// Responses only. Supported efforts depend on the selected model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", ts(optional = nullable))]
    pub reasoning_effort: Option<String>,
}
