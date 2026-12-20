//! Provider routing, settings and the resolved context window.
use super::*;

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
    pub fn default_model(self) -> &'static str {
        match self {
            Self::DeepSeek => "deepseek-chat",
            Self::Gpt => "gpt-6.2-sol",
            Self::Chat => "gpt-4o-mini",
            Self::Anthropic => "claude-sonnet-4-6",
            Self::Vertex => "gemini-2.5-pro",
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
fn default_effort() -> String {
    "medium".to_owned()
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

pub(crate) fn parse_reasoning(value: &str) -> Result<Reasoning, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "low" => Ok(Reasoning::Low),
        "medium" | "" => Ok(Reasoning::Medium),
        "high" => Ok(Reasoning::High),
        other => Err(format!(
            "unknown reasoning effort {other:?}; use low, medium or high"
        )),
    }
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
        ModelError::ContextLimit => {
            "the model rejected the input as exceeding its context window".to_owned()
        }
        ModelError::Incomplete => {
            "model response was interrupted or incomplete. Check your connection, then try again."
                .to_owned()
        }
        ModelError::Refused => "the model declined the request".to_owned(),
        ModelError::InvalidResponse => "the model returned an invalid response".to_owned(),
        ModelError::NotSent => "request was not sent".to_owned(),
    }
}

pub(super) fn key_env(config: &GeneralConfig) -> String {
    config
        .api_key_env
        .clone()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| config.provider.default_key_env().to_owned())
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

#[derive(Clone, Debug)]
pub(super) struct ModelPricing {
    pub(super) context_window: u64,
    pub(super) max_output: u64,
    pub(super) input_per_m: f64,
    pub(super) cached_per_m: f64,
    pub(super) output_per_m: f64,
    pub(super) efforts: &'static str,
}

pub(super) fn model_pricing(model: &str) -> Option<ModelPricing> {
    let lower = model.to_ascii_lowercase();
    let (window, max_output, input, cached, output, efforts) = if lower.contains("gpt-6.2-sol") {
        (256_000, 64_000, 1.25, 0.125, 10.0, "low medium high")
    } else if lower.contains("gpt-6.2-astra") {
        (400_000, 64_000, 2.5, 0.25, 15.0, "low medium high")
    } else if lower.contains("gpt-6.1-sol") {
        (256_000, 64_000, 1.1, 0.11, 9.0, "low medium high")
    } else if lower.contains("gpt-6.1-terra") {
        (256_000, 64_000, 2.0, 0.2, 12.0, "low medium high")
    } else if lower.contains("gpt-5") {
        (400_000, 128_000, 1.25, 0.125, 10.0, "low medium high")
    } else if lower.contains("gpt-4o-mini") {
        (128_000, 16_384, 0.15, 0.075, 0.6, "low medium high")
    } else if lower.contains("gpt-4o") {
        (128_000, 16_384, 2.5, 1.25, 10.0, "low medium high")
    } else if lower.contains("deepseek-reasoner") {
        (128_000, 64_000, 0.55, 0.14, 2.19, "low medium high")
    } else if lower.contains("deepseek") {
        (128_000, 8_192, 0.27, 0.07, 1.1, "low medium high")
    } else if lower.contains("claude-opus") {
        (200_000, 64_000, 15.0, 1.5, 75.0, "low medium high")
    } else if lower.contains("claude-sonnet") || lower.contains("claude-fable") {
        (200_000, 64_000, 3.0, 0.3, 15.0, "low medium high")
    } else if lower.contains("claude-haiku") {
        (200_000, 64_000, 1.0, 0.1, 5.0, "low medium high")
    } else if lower.contains("gemini") {
        (1_048_576, 65_536, 1.25, 0.31, 10.0, "low medium high")
    } else if lower.contains("grok") {
        (256_000, 32_000, 3.0, 0.75, 15.0, "low medium high")
    } else if lower.contains("mistral") {
        (128_000, 16_384, 2.0, 0.2, 6.0, "low medium high")
    } else {
        return None;
    };
    Some(ModelPricing {
        context_window: window,
        max_output,
        input_per_m: input,
        cached_per_m: cached,
        output_per_m: output,
        efforts,
    })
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
            Ok(slot.stored.config.clone().unwrap_or_else(|| self.config()))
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
        let mut config = guard.stored.config.clone().unwrap_or_else(|| self.config());
        update(&mut config);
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
