//! Provider routing, settings and the resolved context window.
use super::*;
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProviderKind {
    #[serde(rename = "deepseek", alias = "deep-seek")]
    DeepSeek,
    #[default]
    #[serde(rename = "openai-responses", alias = "gpt", alias = "openai")]
    Gpt,
    #[serde(rename = "openai-chat", alias = "chat", alias = "compatible")]
    Chat,
    #[serde(rename = "anthropic", alias = "claude")]
    Anthropic,
    #[serde(rename = "vertex")]
    Vertex,
}

impl ProviderKind {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "deepseek" | "deep-seek" => Some(Self::DeepSeek),
            "openai-responses" | "gpt" | "openai" => Some(Self::Gpt),
            "openai-chat" | "chat" | "compatible" => Some(Self::Chat),
            "anthropic" | "claude" => Some(Self::Anthropic),
            "vertex" => Some(Self::Vertex),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DeepSeek => "deepseek",
            Self::Gpt => "openai-responses",
            Self::Chat => "openai-chat",
            Self::Anthropic => "anthropic",
            Self::Vertex => "vertex",
        }
    }
    pub fn default_key_env(self) -> &'static str {
        match self {
            Self::DeepSeek => "DEEPSEEK_API_KEY",
            Self::Gpt => "OPENAI_API_KEY",
            Self::Chat => "OPENAI_API_KEY",
            Self::Anthropic => "ANTHROPIC_API_KEY",
            Self::Vertex => "GOOGLE_CLOUD_PROJECT",
        }
    }
    pub(super) fn adapter(self) -> Provider {
        match self {
            Self::DeepSeek => Provider::DeepSeek,
            Self::Gpt => Provider::Gpt,
            Self::Chat => Provider::Chat,
            Self::Anthropic => Provider::Anthropic,
            Self::Vertex => Provider::Chat,
        }
    }
}

fn default_model() -> String {
    ProviderKind::default().default_model().to_owned()
}
fn default_reserve() -> u64 {
    16_384
}
fn default_keep_recent() -> u64 {
    20_000
}
fn default_theme() -> String {
    "dark".to_owned()
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompactionOverride {
    #[serde(default)]
    pub threshold_tokens: Option<u64>,
    #[serde(default)]
    pub reserve_tokens: Option<u64>,
    #[serde(default)]
    pub keep_recent_tokens: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompactionConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub threshold_tokens: Option<u64>,
    #[serde(default = "default_reserve")]
    pub reserve_tokens: u64,
    #[serde(default = "default_keep_recent")]
    pub keep_recent_tokens: u64,
    #[serde(default)]
    pub model_overrides: BTreeMap<String, CompactionOverride>,
}

impl Default for CompactionConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            threshold_tokens: None,
            reserve_tokens: default_reserve(),
            keep_recent_tokens: default_keep_recent(),
            model_overrides: BTreeMap::new(),
        }
    }
}

impl GeneralConfig {
    pub(super) fn limits(&self) -> jeeves_kernel::context::Limits {
        let defaults = CompactionConfig::default();
        let base = self.compaction.as_ref().unwrap_or(&defaults);
        let key = format!("{}/{}", self.provider.as_str(), self.model);
        let entry = base.model_overrides.get(&key);
        jeeves_kernel::context::Limits::new(
            context_window_for(self),
            entry
                .and_then(|v| v.reserve_tokens)
                .unwrap_or(base.reserve_tokens),
            base.enabled,
            entry
                .and_then(|v| v.threshold_tokens)
                .or(base.threshold_tokens),
            entry
                .and_then(|v| v.keep_recent_tokens)
                .unwrap_or(base.keep_recent_tokens),
        )
    }

    /// Keep resolved values separate from the editable per-model rules.
    pub fn effective_compaction(&self) -> Value {
        let resolved = apply_gateway_route(self).limits();
        json!({
            "enabled": resolved.summarize_at.is_some(),
            "threshold_tokens": resolved.summarize_at,
            "reserve_tokens": resolved.reserve,
            "keep_recent_tokens": resolved.keep_recent,
        })
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GatewayConfig {
    pub api_base: String,
    #[serde(default)]
    pub api_key_env: Option<String>,
    #[serde(default)]
    pub anthropic_api_base: Option<String>,
    #[serde(default)]
    pub accounts: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GeneralConfig {
    #[serde(default)]
    pub provider: ProviderKind,
    #[serde(default = "default_model")]
    pub model: String,
    #[serde(default)]
    pub api_base: Option<String>,
    #[serde(default)]
    pub api_key_env: Option<String>,
    #[serde(default = "default_effort")]
    pub reasoning: String,
    #[serde(default)]
    pub auth: String,
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default)]
    pub context_window: Option<u64>,
    #[serde(default)]
    pub compaction: Option<CompactionConfig>,
    #[serde(default)]
    pub gateway: Option<GatewayConfig>,
    #[serde(default)]
    pub project_scripts: BTreeMap<String, Vec<Value>>,
    /// Explicit user deny rules: matching commands are refused before approval.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deny_commands: Vec<String>,
}

/// A key variable dedicated to one custom endpoint. Custom routes never alias
/// a provider's official key variable, which may already hold that provider's
/// own account key in the environment.
pub fn custom_key_env(base: &str) -> String {
    let digest = format!(
        "{:x}",
        Sha256::digest(base.trim().trim_end_matches('/').as_bytes())
    );
    format!(
        "JEEVES_ENDPOINT_{}_API_KEY",
        digest[..10].to_ascii_uppercase()
    )
}

impl GeneralConfig {
    /// The custom endpoint this connection talks to, if it is not the
    /// provider's built-in address.
    pub fn custom_endpoint(&self) -> Option<String> {
        if let Some(gateway) = &self.gateway {
            let base = gateway.api_base.trim().trim_end_matches('/');
            if !base.is_empty() {
                return Some(base.to_owned());
            }
        }
        self.api_base
            .as_deref()
            .map(str::trim)
            .filter(|base| !base.is_empty())
            .map(str::to_owned)
    }

    pub fn key_env(&self) -> String {
        if let Some(gateway) = &self.gateway
            && let Some(name) = gateway
                .api_key_env
                .as_deref()
                .map(str::trim)
                .filter(|name| !name.is_empty())
        {
            return name.to_owned();
        }
        if let Some(name) = self
            .api_key_env
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
        {
            return name.to_owned();
        }
        if self.custom_endpoint().is_some() {
            String::new()
        } else {
            self.provider.default_key_env().to_owned()
        }
    }
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            provider: ProviderKind::default(),
            model: default_model(),
            api_base: None,
            api_key_env: None,
            reasoning: default_effort(),
            auth: String::new(),
            theme: default_theme(),
            context_window: None,
            compaction: None,
            gateway: None,
            project_scripts: BTreeMap::new(),
            deny_commands: Vec::new(),
        }
    }
}

/// Apply the configured gateway route for the selected model. Claude names
/// use the Anthropic Messages route at the base (or anthropic_api_base),
/// Gemini names use Chat Completions at the base, everything else Responses.
pub fn apply_gateway_route(config: &GeneralConfig) -> GeneralConfig {
    let mut routed = config.clone();
    let Some(gateway) = config.gateway.as_ref() else {
        return routed;
    };
    let base = gateway.api_base.trim().trim_end_matches('/');
    if base.is_empty() {
        return routed;
    }
    let model = config.model.to_ascii_lowercase();
    if model.contains("claude-") {
        routed.provider = ProviderKind::Anthropic;
        let anthropic = gateway
            .anthropic_api_base
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| value.trim_end_matches('/').to_owned())
            .unwrap_or_else(|| base.strip_suffix("/v1").unwrap_or(base).to_owned());
        routed.api_base = Some(anthropic);
    } else if model.contains("gemini-") {
        routed.provider = ProviderKind::Chat;
        routed.api_base = Some(base.to_owned());
    } else {
        routed.provider = ProviderKind::Gpt;
        routed.api_base = Some(base.to_owned());
    }
    routed.auth = "api_key".to_owned();
    if gateway
        .api_key_env
        .as_deref()
        .is_some_and(|env| !env.trim().is_empty())
    {
        routed.api_key_env = gateway.api_key_env.clone();
    }
    routed
}

pub(super) fn model_error_text(error: ModelError) -> String {
    match error {
        ModelError::Configuration => "model adapter configuration is invalid".to_owned(),
        error @ ModelError::Transport(_) => {
            format!("{error}. Check your connection and model settings, then try again.")
        }
        error @ ModelError::Interrupted(_) => {
            format!("{error}. Check your connection, then try again.")
        }
        ModelError::Http(status) if matches!(status.as_u16(), 502..=504) => format!(
            "model service or gateway is temporarily unavailable (HTTP {status}). Try again in a moment.",
            status = status.as_u16()
        ),
        ModelError::Http(status) => format!("model provider returned HTTP {}", status.as_u16()),
        ModelError::RateLimited {
            quota_exhausted: true,
            ..
        } => "the model provider account has no remaining quota or credit".to_owned(),
        ModelError::RateLimited { .. } => {
            "the model provider rate limited the request. Try again in a moment.".to_owned()
        }
        ModelError::Overloaded(status) => format!(
            "model service or gateway is temporarily unavailable (HTTP {}). Try again in a moment.",
            status.as_u16()
        ),
        ModelError::ContextLimit => {
            "the model rejected the input as exceeding its context window".to_owned()
        }
        ModelError::OutputLimit => {
            "the model stopped at its output token limit before completing its reply or tool call".to_owned()
        }
        ModelError::Incomplete => {
            "model response was interrupted or incomplete. Check your connection, then try again."
                .to_owned()
        }
        ModelError::Refused => "the model declined the request".to_owned(),
        ModelError::InvalidResponse => "the model returned an invalid response".to_owned(),
        ModelError::NotSent => {
            "budget_stopped: this session's cost limit was reached or its cost is unknown, so no model request was sent"
                .to_owned()
        }
    }
}

pub(super) fn key_env(config: &GeneralConfig) -> String {
    config.key_env()
}

pub(crate) fn build_general_client(
    config: &GeneralConfig,
    key: &str,
    extra_headers: &[(String, String)],
    base: Option<&str>,
    reasoning: Reasoning,
) -> Result<Client, String> {
    let mut client = if config.auth == "none" {
        Client::anonymous(config.provider.adapter(), &config.model)
    } else {
        Client::new_for(config.provider.adapter(), &config.model, key)
    }
    .map_err(model_error_text)?;
    if let Some(base) = base.filter(|value| !value.trim().is_empty()) {
        client = client.with_api_base(base).map_err(model_error_text)?;
    }
    if !extra_headers.is_empty() {
        client = client.with_extra_headers(extra_headers.to_vec());
    }
    Ok(client.with_reasoning(reasoning))
}

fn context_window(model: &str) -> u64 {
    model_pricing(model).map_or(128_000, |pricing| pricing.context_window)
}

pub(super) fn context_window_for(config: &GeneralConfig) -> u64 {
    config
        .context_window
        .filter(|window| *window > 0)
        .unwrap_or_else(|| context_window(&config.model))
}

impl GeneralHost {
    pub fn config(&self) -> GeneralConfig {
        self.inner
            .config
            .read()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    /// Change the in-memory provider/model selection for CLI overrides without
    /// rewriting the user's saved config.
    pub fn override_config(&self, update: impl FnOnce(&mut GeneralConfig)) -> GeneralConfig {
        if let Ok(mut guard) = self.inner.config.write() {
            update(&mut guard);
            guard.clone()
        } else {
            self.config()
        }
    }

    pub fn configure(&self, update: impl FnOnce(&mut GeneralConfig)) -> io::Result<GeneralConfig> {
        let mut guard = self
            .inner
            .config
            .write()
            .map_err(|_| io::Error::other("config lock poisoned"))?;
        let path = self.inner.general_dir.join("config.json");
        let saved = jeeves_runtime::Store::<GeneralConfig>::open(&path)?.update(|config| {
            update(config);
            Ok(config.clone())
        })?;
        *guard = saved.clone();
        Ok(saved)
    }

    pub fn settings(&self) -> crate::workbench::state::Settings {
        crate::workbench::state::load_settings(&self.inner.general_dir)
    }

    pub fn save_setting(
        &self,
        key: &str,
        value: Option<&Value>,
    ) -> Result<crate::workbench::state::Settings, String> {
        crate::workbench::state::save_setting(&self.inner.general_dir, key, value)
    }

    /// A never-configured host may use defaults. A lost or malformed
    /// configuration must be reported before any provider request.
    pub fn config_problem(&self) -> Option<String> {
        jeeves_runtime::Store::<GeneralConfig>::load(self.inner.general_dir.join("config.json"))
            .err()
            .map(|e| format!("Cannot read config.json: {e}"))
    }

    /// Repair is explicit. Save the original bytes before atomic publication,
    /// and recheck under the same writer lock used by configure().
    pub fn repair_config(&self) -> Result<PathBuf, String> {
        let mut guard = self
            .inner
            .config
            .write()
            .map_err(|_| "config lock poisoned")?;
        let path = self.inner.general_dir.join("config.json");
        let backup = jeeves_runtime::Store::<GeneralConfig>::repair_invalid(path)
            .map_err(|e| format!("Cannot reset config.json: {e}"))?;
        *guard = GeneralConfig::default();
        Ok(backup)
    }

    pub async fn session_config(&self, id: &str) -> Result<GeneralConfig, String> {
        self.read_session_slot(id, |slot, _| {
            let mut config = slot.stored.config.clone().unwrap_or_else(|| self.config());
            self.reconcile_model(&mut config);
            Ok(config)
        })
        .await
    }

    pub async fn update_session_config(
        &self,
        id: &str,
        update: impl FnOnce(&mut GeneralConfig),
    ) -> Result<GeneralConfig, String> {
        let slot = self.slot(id).await?;
        let mut guard = slot.lock().await;
        let _writer = guard.begin_update()?;
        if guard.stored.decision.is_some() {
            return Err("Resolve the pending decision first.".into());
        }
        let mut config = guard.stored.config.clone().unwrap_or_else(|| self.config());
        update(&mut config);
        self.reconcile_model(&mut config);
        let model = self.model_entry(&config);
        if let Some(level) = model.fit(&config.reasoning) {
            config.reasoning = level.to_owned();
        }
        guard.stored.meta.provider = config.provider.as_str().to_owned();
        guard.stored.meta.model = config.model.clone();
        guard.stored.meta.updated_at = now_ms();
        guard.stored.suggestion = None;
        guard.stored.config = Some(config.clone());
        self.save_session(&mut guard)?;
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_limit_error_covers_replies_and_tool_calls() {
        let text = model_error_text(ModelError::OutputLimit);
        assert!(text.contains("reply or tool call"), "{text}");
    }

    #[test]
    fn gateway_routes_claude_gemini_and_other_models() {
        let gateway = GatewayConfig {
            api_base: "https://gateway.example/v1".to_owned(),
            api_key_env: Some("GATEWAY_KEY".to_owned()),
            anthropic_api_base: None,
            accounts: BTreeMap::new(),
        };
        let mut config = GeneralConfig {
            gateway: Some(gateway),
            ..Default::default()
        };
        config.model = "claude-opus-5-5".to_owned();
        let routed = apply_gateway_route(&config);
        assert_eq!(routed.provider, ProviderKind::Anthropic);
        assert_eq!(routed.api_base.as_deref(), Some("https://gateway.example"));
        assert_eq!(routed.api_key_env.as_deref(), Some("GATEWAY_KEY"));
        assert_eq!(routed.auth, "api_key");
        config.model = "gemini-4-neon".to_owned();
        let routed = apply_gateway_route(&config);
        assert_eq!(routed.provider, ProviderKind::Chat);
        assert_eq!(
            routed.api_base.as_deref(),
            Some("https://gateway.example/v1")
        );
        config.model = "gpt-6.2-sol".to_owned();
        let routed = apply_gateway_route(&config);
        assert_eq!(routed.provider, ProviderKind::Gpt);
        assert_eq!(
            routed.api_base.as_deref(),
            Some("https://gateway.example/v1")
        );
        config.gateway.as_mut().unwrap().anthropic_api_base =
            Some("https://gateway.example/anthropic".to_owned());
        config.model = "claude-fable-5".to_owned();
        let routed = apply_gateway_route(&config);
        assert_eq!(
            routed.api_base.as_deref(),
            Some("https://gateway.example/anthropic")
        );
    }
}

#[cfg(test)]
mod key_env_tests {
    use super::*;

    #[test]
    fn custom_endpoints_never_fall_back_to_the_official_key_variable() {
        let mut config = GeneralConfig {
            provider: ProviderKind::DeepSeek,
            ..Default::default()
        };
        assert_eq!(config.key_env(), "DEEPSEEK_API_KEY");
        config.api_base = Some("https://gateway.example/v1".into());
        assert_eq!(config.key_env(), "");
        config.api_key_env = Some("GATEWAY_KEY".into());
        assert_eq!(config.key_env(), "GATEWAY_KEY");

        let mut gateway = GeneralConfig {
            provider: ProviderKind::DeepSeek,
            gateway: Some(GatewayConfig {
                api_base: "https://gateway.example/v1".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(gateway.key_env(), "");
        gateway.api_key_env = Some("OUTER_KEY".into());
        assert_eq!(gateway.key_env(), "OUTER_KEY");
        gateway.gateway.as_mut().unwrap().api_key_env = Some("GATEWAY_KEY".into());
        assert_eq!(gateway.key_env(), "GATEWAY_KEY");

        let derived = custom_key_env("https://gateway.example/v1/");
        assert_eq!(derived, custom_key_env("https://gateway.example/v1"));
        assert_ne!(derived, "DEEPSEEK_API_KEY");
        assert!(derived.starts_with("JEEVES_ENDPOINT_") && derived.ends_with("_API_KEY"));
    }
}
