//! Stored configuration types shared with the generated protocol.
use serde::{Deserialize, Serialize};

/// The **read view** of config. Fields are deliberately complete and non-optional: reading it yields the full current state.
#[derive(Debug, Clone, Serialize, Deserialize, crate::TS, crate::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
#[ts(export_to = "v2/")]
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
#[derive(Debug, Clone, Default, Serialize, Deserialize, crate::TS, crate::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(rename_all = "camelCase")]
#[ts(export_to = "v2/")]
pub struct SettingsPatch {
    #[ts(optional = nullable)]
    pub max_tokens: Option<i32>,
    #[ts(optional = nullable)]
    pub history_turns: Option<i32>,
    #[ts(optional = nullable)]
    pub consolidate_every: Option<i32>,
    #[ts(optional = nullable)]
    pub retrieval_top_k: Option<i32>,
    /// Whole-table replacement of the allowlist (`runtime.exec_allow`) — what "remember this command" writes.
    #[ts(optional = nullable)]
    pub exec_allow: Option<Vec<String>>,
    /// Whole-table replacement of the directories "remember this" accepted for **writes**
    /// (`write_file`/`edit` no longer ask inside them). Remembering a directory never widens the
    /// writable boundary — the containment check still runs first.
    #[ts(optional = nullable)]
    pub write_allow_dirs: Option<Vec<String>>,
    /// When true, a platform model's quota exhaustion (HTTP 429) or a network error may fall
    /// through to one of the person's own models for the same turn. Never switches on other
    /// errors. Human-only, default false.
    #[ts(optional = nullable)]
    pub model_auto_switch_to_byok: Option<bool>,
    /// The three capability switches (`runtime.exec_enabled` / `runtime.write_enabled` / `runtime.delegate_enabled`). A saved value
    /// overrides the environment, and takes effect on the next turn without a restart.
    #[ts(optional = nullable)]
    pub exec_enabled: Option<bool>,
    #[ts(optional = nullable)]
    pub write_enabled: Option<bool>,
    #[ts(optional = nullable)]
    pub delegate_enabled: Option<bool>,
}

/// Explicit declarations for the profile's main model; absent fields retain defaults.
#[derive(
    Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, crate::TS, crate::JsonSchema,
)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(rename_all = "camelCase", export_to = "v2/")]
pub struct ModelCapabilities {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub tools: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub context_window: Option<i32>,
    /// Responses only. Supported efforts depend on the selected model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub reasoning_effort: Option<String>,
}
