//! `jeeves-model` — model access.
//!
//! loop speaks only one dialect: the Anthropic Messages shape (system/messages/tools in,
//! content blocks out). Providers plug in via three wire formats:
//!
//!   * anthropic native format → Anthropic, Kimi/Moonshot, GLM/Z.ai, MiniMax
//!   * Responses native format -> OpenAI, with encrypted continuation
//!   * openai compatible format -> Gemini, DeepSeek, OpenRouter, xAI ...
//!   * local inference → Ollama (same openai compatible format, no key needed)
//!
//! Differences from the Python version (deliberate):
//!   * no more `SimpleNamespace` fake objects — these are real types;
//!   * streaming is a separate path (`Provider::stream`): text is streamed to `on_text` as
//!     it arrives, and the fully assembled answer is still returned at the end, so loop
//!     shares one logic across both paths, and the dashboard's typewriter effect uses it.

pub mod anthropic;
pub mod attempts;
pub mod budget;
pub mod capabilities;
mod continuation;
pub mod error;
pub mod fallback;
pub mod image_meta;
pub mod meter;
pub mod mock;
pub mod model;
pub mod models_admin;
pub mod openai;
pub mod responses;
pub mod retry;
pub mod routing;
pub mod run_routes;
pub mod sse;
pub mod tokens;

pub use error::ProviderError;

use std::sync::Arc;
use std::time::Duration;

use jeeves_config::Settings;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    User,
    Assistant,
}

/// content block of Anthropic Messages. `tag = "type"` + snake_case makes the serialized
/// output byte-identical to Anthropic's wire format, so anthropic.rs barely converts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    /// Local checkpoint metadata stripped before the physical request.
    ContinuationRoute {
        route: String,
    },
    /// OpenAI-compatible thinking continuation; never rendered as assistant answer text.
    OpenAiReasoning {
        text: String,
    },
    /// Native encrypted reasoning, retained in local checkpoints for Responses continuation.
    ResponseItem {
        item: serde_json::Value,
    },
    /// Anthropic-wire extended thinking. Never answer text; within a tool-use turn the block
    /// (with its signature) must go back verbatim, so it is kept in working memory. Other
    /// wires drop it.
    Thinking {
        thinking: String,
        #[serde(default)]
        signature: String,
    },
    /// Anthropic-wire thinking the provider encrypted; replayed as-is, never shown.
    RedactedThinking {
        data: String,
    },
    Text {
        text: String,
    },
    ToolUse {
        id: String,
        name: String,
        input: serde_json::Value,
        /// Gemini thinking models attach `thought_signature` to tool_call; the next turn
        /// must pass it back verbatim or 400. Only Gemini over the openai wire sets it;
        /// deserialization defaults to None and serializing None emits nothing — the
        /// Anthropic wire never sees this field.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        extra: Option<serde_json::Value>,
    },
    ToolResult {
        tool_use_id: String,
        content: String,
    },
    /// An image handed to the model: raw bytes, base64, no path — the model sees pixels,
    /// not a filename. `media_type` is an IANA image type ("image/png", "image/jpeg", …).
    /// The Anthropic wire wraps this in a `source` object (see anthropic.rs); the OpenAI
    /// wire becomes a data URI in array content (see openai.rs).
    Image {
        media_type: String,
        data: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub content: Vec<ContentBlock>,
}

impl Message {
    pub fn user_text(text: impl Into<String>) -> Self {
        Self {
            role: Role::User,
            content: vec![ContentBlock::Text { text: text.into() }],
        }
    }

    /// Join the plain text of a message (ignoring tool call blocks).
    pub fn text(&self) -> String {
        self.content
            .iter()
            .filter_map(|b| match b {
                ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }
}

pub use jeeves_kernel::ToolSchema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    EndTurn,
    ToolUse,
    MaxTokens,
    /// The runtime halted after an unconfirmed external effect.
    UncertainEffect,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Usage {
    /// The wire omitted one or both token counts. Local estimates may still size the next prompt.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub incomplete: bool,
    /// Complete input, including cache reads and writes on every wire.
    pub input_tokens: i64,
    pub output_tokens: i64,
    /// Tokens this call read **from** the provider's prompt cache (billed at a fraction of
    /// the input price). OpenAI spells it `prompt_tokens_details.cached_tokens`, Anthropic
    /// `cache_read_input_tokens`; both land here, so a turn's real cost is one subtraction.
    #[serde(default)]
    pub cache_read_input_tokens: i64,
    /// Tokens this call **wrote into** the cache (Anthropic only, billed at a premium).
    /// Zero elsewhere — the reason to record it is that a cache miss is not free either.
    #[serde(default)]
    pub cache_creation_input_tokens: i64,
    /// Observed context size for this request.
    #[serde(default)]
    pub prompt_tokens: i64,
}

impl Usage {
    /// How large the request's prompt was, for sizing the next one.
    pub fn prompt_size(&self) -> i64 {
        if self.prompt_tokens > 0 {
            self.prompt_tokens
        } else {
            self.input_tokens
        }
    }
}

/// Request-local preference for a directly usable answer. DeepSeek sends
/// `thinking: disabled`, Responses sends `reasoning.effort: none`, and Anthropic
/// omits its thinking budget; other wires keep their configured behavior.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Reasoning {
    #[default]
    ModelDefault,
    Direct,
}

#[derive(Debug, Clone)]
pub struct CreateRequest {
    pub reasoning: Reasoning,
    pub model: String,
    /// The part of the prompt that does not change within a session — soul, model
    /// identity, the method paragraph. Kept apart from `system` because Anthropic needs an
    /// explicit `cache_control` boundary: a prefix marked once is read back at a fraction
    /// of the input price on every later turn. Other wires simply concatenate it: a prefix
    /// that never changes already hits their automatic cache.
    pub cache_prefix: Option<String>,
    pub system: Option<String>,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolSchema>,
    pub max_tokens: i32,
}

impl CreateRequest {
    /// The system prompt as one string, prefix first — what wires without a cache
    /// boundary send.
    pub fn system_text(&self) -> Option<String> {
        match (&self.cache_prefix, &self.system) {
            (Some(prefix), Some(tail)) if !tail.is_empty() => Some(format!("{prefix}\n\n{tail}")),
            (Some(prefix), _) => Some(prefix.clone()),
            (None, tail) => tail.clone(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct CreateResponse {
    pub stop_reason: StopReason,
    pub usage: Usage,
    pub content: Vec<ContentBlock>,
}

impl CreateResponse {
    pub fn tool_uses(&self) -> Vec<(&str, &str, &serde_json::Value)> {
        self.content
            .iter()
            .filter_map(|b| match b {
                ContentBlock::ToolUse {
                    id, name, input, ..
                } => Some((id.as_str(), name.as_str(), input)),
                _ => None,
            })
            .collect()
    }

    pub fn text(&self) -> String {
        self.content
            .iter()
            .filter_map(|b| match b {
                ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    pub fn text_joined(&self) -> String {
        self.content
            .iter()
            .filter_map(|b| match b {
                ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn http_client(timeout: Duration) -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .connect_timeout(connect_timeout(timeout))
        .read_timeout(timeout)
        .retry(reqwest::retry::never())
        .redirect(reqwest::redirect::Policy::none())
        .build()
}

/// Keep at most `max` characters of `text`, appending `…` when something was cut. Counts
/// characters, not bytes, so a Chinese character is never split.
/// `runtime.llm_timeout_secs` bounds how long a model call may go **silent**, not how long it may
/// run: a streamed reply that keeps sending tokens is never cut off, so a long answer is not
/// truncated and then re-billed by a retry. Connecting gets the same bound, capped at 30 s.
pub(crate) fn connect_timeout(timeout: Duration) -> Duration {
    timeout.min(Duration::from_secs(30))
}

pub fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let head: String = text.chars().take(max).collect();
        format!("{head}…")
    }
}

/// The key of the stand-in input a malformed tool call carries instead of its arguments.
const MALFORMED_INPUT_KEY: &str = "jeeves_malformed_arguments";

/// Decode the arguments a model streamed for one tool call.
///
/// A malformed call is the model's mistake, not a broken response: failing the whole request
/// would end the turn over something the model can fix when told. So the call survives with
/// a stand-in input that the tool registry answers with an error result. Two common slips are
/// repaired instead: empty arguments mean `{}`, and an object encoded twice as a JSON string
/// is decoded once more.
pub fn tool_input(raw: &str) -> serde_json::Value {
    let raw = raw.trim();
    if raw.is_empty() {
        return serde_json::json!({});
    }
    match serde_json::from_str::<serde_json::Value>(raw) {
        Ok(value) if value.is_object() => value,
        Ok(serde_json::Value::String(inner)) => {
            match serde_json::from_str::<serde_json::Value>(&inner) {
                Ok(value) if value.is_object() => value,
                _ => malformed_input(raw, "the arguments are a string, not a JSON object"),
            }
        }
        Ok(_) => malformed_input(raw, "the arguments are not a JSON object"),
        Err(error) => malformed_input(raw, &format!("the arguments are not valid JSON ({error})")),
    }
}

/// The same rule for wires that hand over arguments already decoded.
pub fn tool_input_value(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(_) => value,
        serde_json::Value::Null => serde_json::json!({}),
        serde_json::Value::String(text) => tool_input(&text),
        other => malformed_input(&other.to_string(), "the arguments are not a JSON object"),
    }
}

fn malformed_input(raw: &str, why: &str) -> serde_json::Value {
    serde_json::json!({ MALFORMED_INPUT_KEY: { "error": why, "received": truncate_chars(raw, 400) } })
}

/// The model-facing sentence for a call whose arguments could not be decoded.
pub fn malformed_tool_input(input: &serde_json::Value) -> Option<String> {
    let detail = input.get(MALFORMED_INPUT_KEY)?;
    let why = detail.get("error").and_then(serde_json::Value::as_str)?;
    let received = detail
        .get("received")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    Some(format!(
        "{why}; the call did not run. Received: {received}. Call the tool again with one JSON object that matches its schema."
    ))
}

/// Extracts the outermost `{...}` from a model reply.
/// Reasoning models often wrap JSON in prose, so the whole reply can't be assumed JSON.
pub fn extract_json(text: &str) -> Option<String> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    (end >= start).then(|| text[start..=end].to_string())
}

/// The outlet for token-by-token text. The dashboard's typewriter effect relies on it.
pub type TextSink = std::sync::Arc<dyn Fn(&str) + Send + Sync>;

pub type ProviderFuture<'a> = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<CreateResponse, ProviderError>> + Send + 'a>,
>;

/// A provider only needs to do two things. Think twice before adding a trait method — a
/// smaller interface lets more providers plug in.
///
/// The return type is a manually boxed Future instead of RPITIT: the latter cannot be a
/// trait object, and app-server needs to box different providers into one `Box<dyn Provider>`.
/// The boxed form equals what `#[async_trait]` generates, minus the macro dependency.
pub trait Provider: Send + Sync {
    fn validate_continuation(&self, request: &CreateRequest) -> Result<(), ProviderError> {
        if let Some(required) = continuation::required(&request.messages)?
            && self.continuation_route(&request.model).as_deref() != Some(required)
        {
            return Err(continuation::wrong_route());
        }
        Ok(())
    }

    fn continuation_route(&self, _model: &str) -> Option<String> {
        None
    }

    fn create(&self, request: CreateRequest) -> crate::ProviderFuture<'_>;

    /// Streaming version: calls `on_text` as soon as text arrives and returns the **fully assembled
    /// answer** at the end (reassembled tool calls and usage) — loop's logic is identical on both.
    ///
    /// The default falls back to non-streaming: providers without streaming still work, minus
    /// the token-by-token callback.
    fn stream(&self, request: CreateRequest, _on_text: TextSink) -> crate::ProviderFuture<'_> {
        Box::pin(self.create(request))
    }
}

/// Native continuation data must never be silently dropped or sent to a different wire.
pub(crate) fn reject_responses_continuation(request: &CreateRequest) -> Result<(), ProviderError> {
    if request
        .messages
        .iter()
        .flat_map(|message| &message.content)
        .any(|block| matches!(block, ContentBlock::ContinuationRoute { .. }))
    {
        return Err(continuation::wrong_route());
    }
    if request
        .messages
        .iter()
        .flat_map(|message| &message.content)
        .any(|block| match block {
            ContentBlock::ResponseItem { .. } => true,
            ContentBlock::ToolUse {
                extra: Some(extra), ..
            } => extra.get("openaiResponses").is_some(),
            _ => false,
        })
    {
        return Err(ProviderError::Api("This checkpoint contains Responses continuation data; resume with a Responses provider or begin a fresh turn".into()));
    }
    Ok(())
}

/// The native Anthropic, Chat Completions and Responses wire formats. Choosing one decides which HTTP client is used.
/// Lowercase in JSON — the catalog file uses the same words as `JEEVES_PROVIDER`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Wire {
    Anthropic,
    OpenAi,
    DeepSeek,
    Responses,
}

pub struct ProviderInfo {
    pub id: &'static str,
    pub wire: Wire,
    /// Env var holding the key. The key itself never goes into config files — a bearer
    /// token in an mcp.json-style file pasted into a bug report is a leak.
    ///
    /// **Empty = local endpoint** (Ollama): it needs no key, so `resolve` does not look.
    pub key_env: &'static str,
    pub base_url: Option<&'static str>,
    /// Main model (used by loop)
    pub model: &'static str,
    /// Cheap model (retrieval gate, triage, consolidation)
    pub small_model: &'static str,
    /// The **approximate** context window (tokens). One single use: computing "when to compact"
    /// (see `tokens.rs` and `runtime.compact_threshold`).
    ///
    /// Underestimating only compacts earlier (one extra cheap call); overestimating overflows —
    /// so values are always conservative. The real cap is what the provider reports as an
    /// error: those are recognized (`ProviderError::ContextOverflow`) and retried after compaction.
    pub context_window: u32,
    /// Whether the provider's **default models** accept image input. Only gates the friendly
    /// refusal: a text-only provider that receives an image would get an API 400 (which still
    /// becomes `Error:` text), so this flag turns a cryptic remote error into a clear local one.
    /// Wrongly `false` costs a capability; wrongly `true` costs a round trip — be conservative.
    pub vision: bool,
}

impl ProviderInfo {
    /// Whether this provider needs a key. Local inference does not — which is exactly why
    /// it can run offline, at zero cost, without sending the conversation off this machine.
    pub fn needs_key(&self) -> bool {
        !self.key_env.is_empty()
    }
}

/// These defaults are just starting points; since models.json is the single configuration
/// path, the active entry there overrides them (`resolve_with`, below).
/// openrouter's default is a `:free` id — it runs at zero cost (rate-limited).
pub static PROVIDERS: &[ProviderInfo] = &[
    ProviderInfo {
        id: "anthropic",
        wire: Wire::Anthropic,
        key_env: "ANTHROPIC_API_KEY",
        base_url: None,
        model: "claude-sonnet-5-5",
        small_model: "claude-haiku-5-5",
        context_window: 1_000_000,
        vision: true,
    },
    ProviderInfo {
        id: "openai",
        wire: Wire::Responses,
        key_env: "OPENAI_API_KEY",
        base_url: None,
        model: "gpt-6.2-sol",
        small_model: "gpt-6-luna",
        context_window: 1_050_000,
        vision: true,
    },
    ProviderInfo {
        id: "openrouter",
        wire: Wire::OpenAi,
        key_env: "OPENROUTER_API_KEY",
        base_url: Some("https://openrouter.ai/api/v1"),
        model: "nvidia/nemotron-3.5-super-vl:free",
        small_model: "nvidia/nemotron-3.5-lightning:free",
        context_window: 1_000_000,
        vision: true,
    },
    ProviderInfo {
        id: "gemini",
        wire: Wire::OpenAi,
        key_env: "GEMINI_API_KEY",
        base_url: Some("https://generativelanguage.googleapis.com/v1beta/openai/"),
        model: "gemini-4-neon",
        small_model: "gemini-4-hydrogen",
        context_window: 1_048_576,
        vision: true,
    },
    ProviderInfo {
        id: "deepseek",
        wire: Wire::DeepSeek,
        key_env: "DEEPSEEK_API_KEY",
        base_url: Some("https://api.deepseek.com"),
        model: "deepseek-v4-pro",
        small_model: "deepseek-flash",
        context_window: 1_048_576,
        vision: false,
    },
    ProviderInfo {
        id: "minimax",
        wire: Wire::Anthropic,
        key_env: "MINIMAX_API_KEY",
        base_url: Some("https://api.minimax.cn/anthropic"),
        model: "MiniMax-M3.1-Flash",
        small_model: "MiniMax-M3",
        context_window: 1_000_000,
        vision: true,
    },
    ProviderInfo {
        id: "kimi",
        wire: Wire::Anthropic,
        key_env: "MOONSHOT_API_KEY",
        base_url: Some("https://api.moonshot.ai/anthropic"),
        model: "kimi-k3.1-pro",
        small_model: "kimi-k2.7-code",
        context_window: 1_048_576,
        vision: true,
    },
    ProviderInfo {
        id: "glm",
        wire: Wire::Anthropic,
        key_env: "ZHIPU_API_KEY",
        base_url: Some("https://api.z.ai/api/anthropic"),
        model: "glm-5.3",
        small_model: "glm-5.3-flash",
        context_window: 1_000_000,
        vision: false,
    },
    ProviderInfo {
        id: "xai",
        wire: Wire::Responses,
        key_env: "XAI_API_KEY",
        base_url: Some("https://api.x.ai/v1"),
        model: "grok-4.7",
        small_model: "grok-4.3",
        context_window: 500_000,
        vision: true,
    },
    ProviderInfo {
        id: "opencode_zen",
        wire: Wire::OpenAi,
        key_env: "OPENCODE_ZEN_API_KEY",
        base_url: Some("https://opencode.ai/inference/openai/v1"),
        model: "deepseek-v4.1-flash-free",
        small_model: "deepseek-v4.1-flash-free",
        context_window: 200_000,
        vision: true,
    },
    ProviderInfo {
        id: "opencode_go",
        wire: Wire::OpenAi,
        key_env: "OPENCODE_GO_API_KEY",
        base_url: Some("https://opencode.ai/inference/go/openai/v1"),
        model: "deepseek-v4.1-flash",
        small_model: "deepseek-v4.1-flash",
        context_window: 1_000_000,
        vision: true,
    },
    ProviderInfo {
        id: "ollama",
        wire: Wire::OpenAi,
        key_env: "",
        base_url: Some("http://127.0.0.1:11434/v1"),
        model: "qwen3.5:9b",
        small_model: "qwen3.5:4b",
        context_window: 32_768,
        vision: true,
    },
];

/// Where to get a key. Included in error messages, saving the user a search.
fn key_url(id: &str) -> Option<&'static str> {
    match id {
        "anthropic" => Some("https://console.anthropic.com/settings/keys"),
        "openai" => Some("https://platform.openai.com/api-keys"),
        "gemini" => Some("https://aistudio.google.com/apikey"),
        "deepseek" => Some("https://platform.deepseek.com/api_keys"),
        "openrouter" => Some("https://openrouter.ai/keys"),
        "kimi" => Some("https://platform.moonshot.ai/console/api-keys"),
        "glm" => Some("https://z.ai/manage-apikey/apikey-list"),
        "minimax" => Some("https://platform.minimaxi.com/user-center/basic-information"),
        "xai" => Some("https://console.x.ai"),
        "opencode_zen" | "opencode_go" => Some("https://opencode.ai/zen"),
        _ => None,
    }
}

pub fn lookup(id: &str) -> Option<&'static ProviderInfo> {
    PROVIDERS.iter().find(|p| p.id == id)
}

pub mod catalog;

#[cfg(test)]
#[path = "provider_tests.rs"]
mod provider_tests;

/// End-to-end streaming tests need a local HTTP server and real sockets, hence their own
/// module: slower than pure conversion tests, but they cover "parse → transport → callback".
#[cfg(test)]
#[path = "streaming_tests.rs"]
mod streaming_tests;

#[cfg(test)]
#[path = "image_meta_tests.rs"]
mod image_meta_tests;

/// What remains after key / endpoint / model are resolved — app-server runs loop with it.
///
/// `Arc` instead of `Box`: graph nodes are 'static closures, so it must **own** a client
/// to outlive this turn (both triage paths, classify / quick_reply, need it).
#[derive(Clone)]
pub struct Resolved {
    pub provider_id: String,
    pub client: Arc<dyn Provider>,
    pub model: String,
    pub small_model: String,
    /// Whether this provider's models accept image input (from the catalog row).
    pub vision: bool,
    /// The approximate context window, taken from the catalog row this turn resolved
    /// from. Stored now (it used to live in the static table) because catalog rows are
    /// runtime data — the row may not exist in any 'static table.
    pub context_window: u32,
}

/// Context window for providers not in the table (mocks, evals, self-built gateways).
/// Conservative: compacting early only costs one cheap call; overflowing costs a whole round.
pub const DEFAULT_CONTEXT_WINDOW: u32 = 32_768;

impl Resolved {
    /// The approximate context window for this turn.
    pub fn context_window(&self) -> u32 {
        self.context_window
    }
}

impl std::fmt::Debug for Resolved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Resolved")
            .field("provider_id", &self.provider_id)
            .field("model", &self.model)
            .field("small_model", &self.small_model)
            .finish_non_exhaustive()
    }
}

/// Resolve against the built-in table only. Kept for tests and callers that have no
/// home directory (embeddings); app-server resolves against the loaded catalog.
pub fn resolve(settings: &Settings) -> Result<Resolved, String> {
    resolve_with(settings, &catalog::Catalog::built_in())
}

/// Resolve a usable client from Settings and the **merged** catalog. On a missing key,
/// give **actionable** guidance: where to get a key, which line to add to which file,
/// and which providers exist.
pub fn resolve_with(settings: &Settings, catalog: &catalog::Catalog) -> Result<Resolved, String> {
    resolve_transport(settings, catalog, false, || {})
}

/// Prepare the active model at runtime startup. Once the configuration is valid, the
/// tokenizer can initialize on a blocking worker while the HTTP client loads trust roots.
pub fn resolve_at_startup(
    settings: &Settings,
    catalog: &catalog::Catalog,
) -> Result<Resolved, String> {
    resolve_transport(settings, catalog, false, || {
        tokio::task::spawn_blocking(tokens::warm_tokenizer);
    })
}

/// Image consent names one destination and permits one send. Redirects and retries would
/// transfer the approved pixels outside that contract.
pub fn resolve_screen(settings: &Settings, catalog: &catalog::Catalog) -> Result<Resolved, String> {
    resolve_single_attempt(settings, catalog)
}

/// Resolve one request to its pinned destination without transport retries or redirects.
pub fn resolve_single_attempt(
    settings: &Settings,
    catalog: &catalog::Catalog,
) -> Result<Resolved, String> {
    resolve_transport(settings, catalog, true, || {})
}
fn resolve_transport(
    settings: &Settings,
    catalog: &catalog::Catalog,
    single_destination: bool,
    on_configured: impl FnOnce(),
) -> Result<Resolved, String> {
    let info = catalog.lookup(&settings.provider).ok_or_else(|| {
        format!(
            "unknown JEEVES_PROVIDER '{}'. Options: {}",
            settings.provider,
            catalog.ids().join(", ")
        )
    })?;

    let api_key = settings
        .api_key
        .clone()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .or_else(|| (!info.needs_key()).then(String::new))
        .ok_or_else(|| no_key_message(&info.id, &info.key_env, &catalog.ids().join(", ")))?;

    let model = settings.model.clone().unwrap_or_else(|| info.model.clone());
    let small = settings
        .small_model
        .clone()
        .or_else(|| info.small_model.clone())
        .unwrap_or_else(|| model.clone());
    let small_model = if settings.behavior.as_ref().is_some_and(|p| p.small_main) {
        model.clone()
    } else {
        small.clone()
    };
    let model = if settings.behavior.as_ref().is_some_and(|p| p.default_small) {
        small
    } else {
        model
    };
    let caps = settings.model_capabilities.as_ref();
    capabilities::validate(caps, info.wire, &model)?;
    let base_url = settings
        .base_url
        .clone()
        .or_else(|| info.base_url.clone())
        .or_else(|| (info.wire == Wire::DeepSeek).then(|| openai::DEEPSEEK_BASE.to_owned()));
    let timeout = Duration::from_secs(settings.llm_timeout_secs.max(1) as u64);

    let max_retries = if single_destination {
        0
    } else {
        settings.llm_retries.max(0) as u32
    };
    on_configured();
    let http = http_client(timeout).map_err(|e| e.to_string())?;
    let client: Arc<dyn Provider> = match info.wire {
        Wire::Anthropic => Arc::new(
            anthropic::Client::with_http(&api_key, base_url.as_deref(), http, max_retries)
                .with_thinking(&model, settings.thinking_budget.max(0) as u32),
        ),
        Wire::Responses => Arc::new(
            responses::Client::with_http(&api_key, base_url.as_deref(), http, max_retries)
                .with_reasoning(&model, caps.and_then(|caps| caps.reasoning_effort.clone())),
        ),
        Wire::OpenAi | Wire::DeepSeek => Arc::new(
            openai::Client::with_http(&api_key, base_url.as_deref(), http, max_retries)
                .with_deepseek(info.wire == Wire::DeepSeek)
                .with_reasoning_effort(
                    &model,
                    (info.wire == Wire::DeepSeek)
                        .then(|| caps.and_then(|caps| caps.reasoning_effort.clone()))
                        .flatten(),
                )
                .with_token_limit_retry(!single_destination)
                .with_reasoning_content(
                    info.wire == Wire::DeepSeek || model.starts_with("deepseek-"),
                ),
        ),
    };

    Ok(Resolved {
        provider_id: info.id.clone(),
        client: Arc::new(capabilities::Checked {
            inner: client,
            provider: info.id.clone(),
            endpoint: base_url.unwrap_or_else(|| {
                match info.wire {
                    Wire::Anthropic => anthropic::DEFAULT_BASE,
                    Wire::DeepSeek => openai::DEEPSEEK_BASE,
                    Wire::Responses | Wire::OpenAi => openai::DEFAULT_BASE,
                }
                .into()
            }),
            main_model: model.clone(),
            tools: caps.and_then(|caps| caps.tools).unwrap_or(true),
            wire: info.wire,
        }),
        model,
        small_model,
        context_window: caps
            .and_then(|caps| caps.context_window)
            .map(|value| value as u32)
            .unwrap_or(info.context_window),
        vision: settings.vision.unwrap_or(info.vision),
    })
}

fn no_key_message(id: &str, key_env: &str, known: &str) -> String {
    use std::fmt::Write as _;
    let mut msg = format!("provider '{id}' has no API key.\n");
    if let Some(url) = key_url(id) {
        let _ = writeln!(msg, "  1. Get a key: {url}");
    }
    let _ = writeln!(
        msg,
        "  2. Wire it into Jeeves (`--env {var}` reads the environment and writes nothing; the key goes to the system keychain first):\
         \n       /model add <name> {id} --env {var}",
        var = key_env,
        id = id,
    );
    let _ = writeln!(
        msg,
        "  3. Or hand the key over directly (without a usable keychain it falls back to a plaintext file, and the UI says which one):\
         \n       /model add <name> {id} --key your-key",
        id = id,
    );
    let _ = write!(msg, "Other providers: {known}");
    msg.push_str("\nSwitch to another one: /model use <name> (configured in the REPL and <home>/models.json; the cockpit has no model panel).");
    msg
}
