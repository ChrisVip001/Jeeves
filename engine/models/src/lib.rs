//! Two explicit, stateless provider routes. The caller supplies the model and credentials.
mod anthropic;
mod chat;
mod gpt;
mod history;
mod responses;
mod transport;
pub use history::{set_call_argument, set_reply_text};
pub use responses::ResponsesSession;
pub use transport::TransportFailure;
pub(crate) mod stream;
use futures_util::StreamExt;
use jeeves_kernel::{Call, Model, Reply, Request, Usage};
use reqwest::{
    StatusCode,
    header::{AUTHORIZATION, HeaderValue},
};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    hash::{DefaultHasher, Hash, Hasher},
    sync::{Arc, Mutex, atomic::Ordering},
    time::Duration,
};
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Delta {
    Text(String),
    Reasoning(String),
}

/// An HTTPS endpoint, or plain HTTP on an exact loopback host. Userinfo,
/// queries, fragments and whitespace are never accepted as an endpoint base.
pub fn valid_endpoint_url(raw: &str) -> bool {
    if raw.is_empty()
        || raw.len() > 2048
        || raw
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace() || ch == '\\')
    {
        return false;
    }
    let Ok(url) = reqwest::Url::parse(raw) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return false;
    }
    match url.scheme() {
        "https" => true,
        "http" => matches!(host, "127.0.0.1" | "localhost" | "[::1]"),
        _ => false,
    }
}

pub(crate) fn image_data(url: &str) -> Option<(&'static str, &str)> {
    let rest = url.strip_prefix("data:")?;
    let (meta, data) = rest.split_once(',')?;
    let mime = meta.strip_suffix(";base64")?;
    let mime = match mime {
        "image/png" => "image/png",
        "image/jpeg" | "image/jpg" => "image/jpeg",
        "image/gif" => "image/gif",
        "image/webp" => "image/webp",
        _ => return None,
    };
    if data.is_empty() {
        return None;
    }
    Some((mime, data))
}

/// Per model attempt. Only accepted requests are counted; credentials, prompts
/// and raw response text are never provided to the observer.
#[derive(Clone, Copy, Debug)]
pub enum RequestEvent {
    Started { retry: bool },
    RetryScheduled { delay_ms: u64 },
    Reported(Usage),
}

pub(crate) type DeltaObserver = Arc<Mutex<Box<dyn FnMut(Delta) + Send>>>;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    DeepSeek,
    Gpt,
    Chat,
    Anthropic,
}

impl Provider {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DeepSeek => "deepseek",
            Self::Gpt => "openai-responses",
            Self::Chat => "openai-chat",
            Self::Anthropic => "anthropic",
        }
    }
}
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Reasoning {
    Low,
    #[default]
    Medium,
    High,
    Custom(String),
    ModelDefault,
}
impl Reasoning {
    fn wire(&self) -> Option<&str> {
        match self {
            Self::Low => Some("low"),
            Self::Medium => Some("medium"),
            Self::High => Some("high"),
            Self::Custom(level) => Some(level),
            Self::ModelDefault => None,
        }
    }
}
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    #[error("request declined by host before transmission")]
    NotSent,
    #[error("invalid provider model or credential")]
    Configuration,
    #[error("model connection failed: {0}")]
    Transport(TransportFailure),
    #[error("model response was interrupted: {0}")]
    Interrupted(TransportFailure),
    #[error("provider returned HTTP {0}")]
    Http(StatusCode),
    #[error("provider rate limited the request")]
    RateLimited {
        retry_after_ms: Option<u64>,
        quota_exhausted: bool,
    },
    #[error("model service is temporarily overloaded (HTTP {0})")]
    Overloaded(StatusCode),
    #[error("provider rejected input exceeding its context window")]
    ContextLimit,
    #[error("model stopped at its output token limit")]
    OutputLimit,
    #[error("model output interrupted or incomplete")]
    Incomplete,
    #[error("model declined the request")]
    Refused,
    #[error("invalid model response")]
    InvalidResponse,
}
fn add_usage(total: &mut Usage, part: Usage) {
    fn sum(a: Option<u64>, b: Option<u64>) -> Option<u64> {
        match (a, b) {
            (Some(a), Some(b)) => Some(a.saturating_add(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }
    total.input = sum(total.input, part.input);
    total.output = sum(total.output, part.output);
    total.cached = sum(total.cached, part.cached);
    total.reasoning = sum(total.reasoning, part.reasoning);
}

fn join_instructions(first: String, second: String) -> String {
    match (first.is_empty(), second.is_empty()) {
        (true, _) => second,
        (_, true) => first,
        _ => first + "\n\n" + &second,
    }
}

/// How changing instruction sections are positioned relative to the cached prefix.
#[derive(Clone, Copy, PartialEq, Eq)]
enum InstructionLayout {
    Leading,
    TrailingField,
    TurnSystemMessage,
}

/// Clones share the HTTP connection pool. Conversation state lives in each agent.
#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    auth: Option<HeaderValue>,
    provider: Provider,
    model: String,
    instructions: String,
    instruction_prefix: Option<String>,
    effort: Reasoning,
    prompt_cache_key: Option<String>,
    api_base: Option<String>,
    extra_headers: Vec<(String, String)>,
    observer: Option<DeltaObserver>,
    requests: Option<Arc<dyn Fn(RequestEvent) + Send + Sync>>,
    output_limit: Option<u32>,
    max_retries: u32,
    retry_base_ms: u64,
    retry_budget_ms: u64,
    stall_timeout: Duration,
}
impl Client {
    pub fn model_id(&self) -> &str {
        &self.model
    }

    pub fn provider(&self) -> Provider {
        self.provider
    }

    /// Provisional output for hosts using an interruptible Responses session.
    /// A partial string is never a completed tool call.
    pub fn with_delta_observer(mut self, observe: impl FnMut(Delta) + Send + 'static) -> Self {
        self.observer = Some(Arc::new(Mutex::new(Box::new(observe))));
        self
    }

    pub fn new(provider: Provider, model: &str, token: &str) -> Result<Self, Error> {
        match provider {
            Provider::DeepSeek | Provider::Gpt => {
                let prefix = if provider == Provider::DeepSeek {
                    "deepseek-"
                } else {
                    "gpt-"
                };
                if !model.starts_with(prefix) || model.len() == prefix.len() {
                    return Err(Error::Configuration);
                }
            }
            _ => {}
        }
        Self::new_for(provider, model, token)
    }

    /// Build a client for any provider without the legacy vendor-prefix restriction.
    pub fn new_for(provider: Provider, model: &str, token: &str) -> Result<Self, Error> {
        let mut client = Self::anonymous(provider, model)?;
        client.set_token(token)?;
        Ok(client)
    }

    /// Rotate an existing login without changing the endpoint, observers or HTTP pool.
    pub fn set_token(&mut self, token: &str) -> Result<(), Error> {
        if token.is_empty() || token.contains(char::is_whitespace) {
            return Err(Error::Configuration);
        }
        let mut auth = if self.provider == Provider::Anthropic {
            HeaderValue::from_str(token)
        } else {
            HeaderValue::from_str(&format!("Bearer {token}"))
        }
        .map_err(|_| Error::Configuration)?;
        auth.set_sensitive(true);
        self.auth = Some(auth);
        Ok(())
    }

    /// Explicit no-auth connections never inherit credentials from other services.
    pub fn anonymous(provider: Provider, model: &str) -> Result<Self, Error> {
        if model.trim().is_empty() || model.contains(char::is_whitespace) {
            return Err(Error::Configuration);
        }
        let http = reqwest::Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(120))
            .build()
            .map_err(|_| Error::Configuration)?;
        Ok(Self {
            http,
            auth: None,
            provider,
            model: model.into(),
            instructions: String::new(),
            instruction_prefix: None,
            effort: Reasoning::default(),
            prompt_cache_key: None,
            api_base: None,
            extra_headers: Vec::new(),
            observer: None,
            requests: None,
            output_limit: None,
            max_retries: 2,
            retry_base_ms: 250,
            retry_budget_ms: 90_000,
            stall_timeout: Duration::from_secs(120),
        })
    }

    /// Opt in to a per-request output ceiling for bounded requests such as
    /// background suggestions. Ordinary turns leave the provider's own default.
    pub fn with_output_limit(mut self, tokens: u32) -> Self {
        self.output_limit = Some(tokens);
        self
    }

    /// Bound transport retries and stream liveness for hosts and tests.
    pub fn with_retry_policy(mut self, max_retries: u32, base_ms: u64, budget_ms: u64) -> Self {
        self.max_retries = max_retries;
        self.retry_base_ms = base_ms;
        self.retry_budget_ms = budget_ms;
        self
    }

    /// Treat only real model data as stream activity; heartbeats do not reset it.
    pub fn with_stall_timeout(mut self, timeout: Duration) -> Self {
        self.stall_timeout = timeout;
        self
    }

    pub fn with_request_observer(
        mut self,
        observer: impl Fn(RequestEvent) + Send + Sync + 'static,
    ) -> Self {
        self.requests = Some(Arc::new(observer));
        self
    }

    pub fn with_extra_headers(mut self, headers: Vec<(String, String)>) -> Self {
        self.extra_headers = headers;
        self
    }
    /// Override the provider API prefix. Plain HTTP is allowed only on loopback for local gateways and tests.
    pub fn with_api_base(mut self, base: &str) -> Result<Self, Error> {
        let base = base.trim().trim_end_matches('/');
        if base.is_empty() || !valid_endpoint_url(base) {
            return Err(Error::Configuration);
        }
        self.http = reqwest::Client::builder()
            .https_only(!base.starts_with("http://"))
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(120))
            .build()
            .map_err(|_| Error::Configuration)?;
        self.api_base = Some(base.to_owned());
        Ok(self)
    }
    fn endpoint(&self, suffix: &str, default: &str) -> String {
        match &self.api_base {
            Some(base) => format!("{base}{suffix}"),
            None => default.to_owned(),
        }
    }
    pub fn with_reasoning(mut self, effort: Reasoning) -> Self {
        self.effort = effort;
        self
    }
    /// System instructions for this model client.
    pub fn with_instructions(mut self, text: impl Into<String>) -> Self {
        self.instructions = text.into();
        self.instruction_prefix = None;
        self
    }
    /// Centralizes provider/model prompt-cache layout rules.
    fn instruction_layout(&self) -> InstructionLayout {
        match self.provider {
            Provider::DeepSeek
                if self.model == "deepseek-flash"
                    && matches!(
                        self.api_base.as_deref(),
                        None | Some("https://api.deepseek.com" | "https://api.deepseek.com/v1")
                    ) =>
            {
                InstructionLayout::TurnSystemMessage
            }
            Provider::Gpt if gpt::instructions_follow_input(&self.model) => {
                InstructionLayout::TrailingField
            }
            _ => InstructionLayout::Leading,
        }
    }
    /// Keep the contract separate from workspace and turn guidance so each
    /// provider can place the changing sections after reusable input.
    pub fn with_instruction_sections(
        self,
        contract: String,
        workspace: String,
        communication: String,
    ) -> Self {
        let (prefix, current) = match (self.provider, self.instruction_layout()) {
            (Provider::DeepSeek, _) => (contract, join_instructions(workspace, communication)),
            (_, InstructionLayout::TrailingField) => {
                (join_instructions(contract, workspace), communication)
            }
            _ => {
                return self.with_instructions(join_instructions(
                    join_instructions(contract, workspace),
                    communication,
                ));
            }
        };
        let mut client = self.with_instructions(current);
        client.instruction_prefix = Some(prefix);
        client
    }

    /// Stable prompt-cache routing for successive Responses API turns.
    pub fn with_prompt_cache_session(mut self, session_id: &str) -> Self {
        let mut hash = DefaultHasher::new();
        (session_id, &self.model).hash(&mut hash);
        let first = hash.finish();
        hash.write_u64(first);
        let second = hash.finish();
        // Keep the UUID-shaped routing header used by the ChatGPT connection.
        let hex = format!("{first:016x}{second:016x}");
        self.prompt_cache_key = Some(format!(
            "{}-{}-{}-{}-{}",
            &hex[0..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..32]
        ));
        self
    }
    fn responses_endpoint(&self) -> String {
        self.endpoint("/responses", "https://api.openai.com/v1/responses")
    }
    fn prepare(&self, req: &Request<'_, Value>) -> Result<reqwest::Request, Error> {
        let (url, mut body) = match self.provider {
            Provider::DeepSeek => {
                let mut body = chat::encode(&self.model, self.effort.wire(), req);
                let messages = body["messages"]
                    .as_array_mut()
                    .ok_or(Error::Configuration)?;
                let leading = match (&self.instruction_prefix, self.instruction_layout()) {
                    // Insert changing sections after the latest user message when
                    // the endpoint supports mid-conversation system messages.
                    (Some(prefix), InstructionLayout::TurnSystemMessage) => {
                        if !self.instructions.is_empty() {
                            chat::insert_turn_system_message(messages, &self.instructions)?;
                        }
                        Cow::Borrowed(prefix.as_str())
                    }
                    (Some(prefix), _) => {
                        Cow::Owned(join_instructions(prefix.clone(), self.instructions.clone()))
                    }
                    (None, _) => Cow::Borrowed(self.instructions.as_str()),
                };
                if !leading.is_empty() {
                    messages.insert(0, json!({"role":"system","content": leading}));
                }
                (
                    self.endpoint(
                        "/chat/completions",
                        "https://api.deepseek.com/chat/completions",
                    ),
                    body,
                )
            }
            Provider::Gpt => {
                let mut body = gpt::encode(&self.model, self.effort.wire(), req);
                if let Some(prefix) = &self.instruction_prefix {
                    body["input"]
                        .as_array_mut()
                        .ok_or(Error::Configuration)?
                        .insert(
                            0,
                            json!({
                                "type": "message",
                                "role": "developer",
                                "content": [{"type": "input_text", "text": prefix}]
                            }),
                        );
                }
                if !self.instructions.is_empty() {
                    body["instructions"] = self.instructions.as_str().into();
                }
                if let Some(key) = &self.prompt_cache_key {
                    body["prompt_cache_key"] = key.as_str().into();
                }
                (self.responses_endpoint(), body)
            }
            Provider::Chat => {
                if self.api_base.is_none() {
                    return Err(Error::Configuration);
                }
                let mut body = chat::encode(&self.model, None, req);
                // Send an advertised effort without enabling DeepSeek's thinking protocol.
                if let Reasoning::Custom(level) = &self.effort {
                    body["reasoning_effort"] = json!(level);
                }
                if !self.instructions.is_empty() {
                    body["messages"]
                        .as_array_mut()
                        .ok_or(Error::Configuration)?
                        .insert(0, json!({"role":"system","content": self.instructions}));
                }
                (self.endpoint("/chat/completions", ""), body)
            }
            Provider::Anthropic => (
                self.endpoint("/messages", "https://api.anthropic.com/v1/messages"),
                anthropic::encode(
                    &self.model,
                    &self.instructions,
                    req,
                    anthropic::Options {
                        // Messages requires max_tokens; without a host ceiling
                        // send the model's own maximum so the model decides.
                        max_tokens: self.output_limit.unwrap_or(64_000),
                        effort: self.effort.wire(),
                        cache: true,
                    },
                ),
            ),
        };

        if let Some(limit) = self.output_limit {
            let field = match self.provider {
                Provider::Gpt => "max_output_tokens",
                Provider::Chat | Provider::DeepSeek | Provider::Anthropic => "max_tokens",
            };
            body[field] = limit.into();
        }
        self.request_builder(&url)?
            .json(&body)
            .build()
            .map_err(|_| Error::Configuration)
    }

    fn request_builder(&self, url: &str) -> Result<reqwest::RequestBuilder, Error> {
        let mut builder = self.http.post(url);
        if self.provider == Provider::Anthropic {
            builder = builder.header("anthropic-version", "2023-06-01");
        }
        if let Some(auth) = &self.auth {
            builder = if self.provider == Provider::Anthropic {
                builder.header("x-api-key", auth.clone())
            } else {
                builder.header(AUTHORIZATION, auth.clone())
            };
        }
        if self.provider == Provider::Gpt
            && let Some(key) = &self.prompt_cache_key
        {
            builder = builder.header(
                "session_id",
                HeaderValue::from_str(key).map_err(|_| Error::Configuration)?,
            );
        }
        for (name, value) in &self.extra_headers {
            builder = builder.header(
                reqwest::header::HeaderName::from_bytes(name.as_bytes())
                    .map_err(|_| Error::Configuration)?,
                HeaderValue::from_str(value).map_err(|_| Error::Configuration)?,
            );
        }
        Ok(builder)
    }
}
impl Model for Client {
    type State = Value;
    type Error = Error;
    async fn complete(&mut self, req: Request<'_, Value>) -> Result<Reply<Value>, Error> {
        self.complete_if(req, |_| true).await
    }
}
impl Client {
    /// Admit each final serialized request, including an overflow retry. No header,
    /// credential, message or provider state crosses the callback boundary.
    pub async fn complete_if(
        &mut self,
        req: Request<'_, Value>,
        allow: impl FnMut(usize) -> bool + Send,
    ) -> Result<Reply<Value>, Error> {
        let http = self.http.clone();
        self.complete_with(req, allow, async move |r| {
            http.execute(r)
                .await
                .map_err(|error| Error::Transport(TransportFailure::from_reqwest(&error)))
        })
        .await
    }
    /// Run one complete kernel decision while observing provider text/reasoning deltas.
    pub async fn complete_observed(
        &mut self,
        req: Request<'_, Value>,
        observer: impl FnMut(Delta) + Send + 'static,
    ) -> Result<Reply<Value>, Error> {
        self.complete_streaming(req, observer, || {}).await
    }

    /// Stream provisional text. Roll back just the failed attempt, including
    /// when cancellation drops this future before the response terminates.
    pub async fn complete_streaming(
        &mut self,
        req: Request<'_, Value>,
        observer: impl FnMut(Delta) + Send + 'static,
        discard: impl Fn() + Send + Sync,
    ) -> Result<Reply<Value>, Error> {
        self.complete_streaming_if(req, |_| true, observer, discard)
            .await
    }

    /// Stream provisional text while running `allow` before every transmitted
    /// attempt, including retries. A refused attempt returns `Error::NotSent`
    /// without touching provider state.
    pub async fn complete_streaming_if(
        &mut self,
        req: Request<'_, Value>,
        mut allow: impl FnMut(usize) -> bool + Send,
        mut observer: impl FnMut(Delta) + Send + 'static,
        discard: impl Fn() + Send + Sync,
    ) -> Result<Reply<Value>, Error> {
        use std::sync::atomic::AtomicBool;
        struct Pending<F: Fn()>(Arc<AtomicBool>, F);
        impl<F: Fn()> Pending<F> {
            fn clear(&self) {
                if self.0.swap(false, Ordering::Relaxed) {
                    (self.1)();
                }
            }
        }
        impl<F: Fn()> Drop for Pending<F> {
            fn drop(&mut self) {
                self.clear();
            }
        }
        let emitted = Arc::new(AtomicBool::new(false));
        let pending = Pending(emitted.clone(), discard);
        self.observer = Some(Arc::new(Mutex::new(Box::new(move |delta| {
            emitted.store(true, Ordering::Relaxed);
            observer(delta);
        }))));
        let result = self
            .complete_if(req, |bytes| {
                pending.clear();
                allow(bytes)
            })
            .await;
        self.observer = None;
        if result.is_ok() {
            pending.0.store(false, Ordering::Relaxed);
        }
        result
    }
    async fn send(
        &self,
        req: &Request<'_, Value>,
        allow: &mut impl FnMut(usize) -> bool,
        post: &mut impl AsyncFnMut(reqwest::Request) -> Result<reqwest::Response, Error>,
    ) -> Result<Reply<Value>, Error> {
        let mut attempt: u32 = 0;
        let mut waited_ms: u64 = 0;
        loop {
            let request = self.prepare(req)?;
            let bytes = request
                .body()
                .and_then(|body| body.as_bytes())
                .ok_or(Error::Configuration)?
                .len();
            if !allow(bytes) {
                return Err(Error::NotSent);
            }
            let outcome = match post(request).await {
                Ok(response) => self.receive(response).await,
                Err(error) => Err(error),
            };
            let retry_after_ms = match &outcome {
                Err(Error::Transport(_) | Error::Interrupted(_) | Error::Incomplete) => Some(0),
                Err(Error::RateLimited {
                    quota_exhausted: false,
                    retry_after_ms,
                }) => Some(retry_after_ms.unwrap_or(0)),
                Err(Error::Overloaded(_)) => Some(0),
                _ => None,
            };
            let Some(server_hint) = retry_after_ms else {
                return outcome;
            };
            if attempt >= self.max_retries {
                return outcome;
            }
            let backoff = self
                .retry_base_ms
                .saturating_mul(1u64 << attempt.min(8))
                .max(server_hint)
                .min(60_000);
            if waited_ms.saturating_add(backoff) > self.retry_budget_ms {
                return outcome;
            }
            attempt += 1;
            if let Some(observer) = &self.requests {
                observer(RequestEvent::RetryScheduled { delay_ms: backoff });
            }
            waited_ms = waited_ms.saturating_add(backoff);
            tokio::time::sleep(Duration::from_millis(backoff)).await;
        }
    }
    async fn send_reply(
        &self,
        req: &Request<'_, Value>,
        allow: &mut impl FnMut(usize) -> bool,
        post: &mut impl AsyncFnMut(reqwest::Request) -> Result<reqwest::Response, Error>,
    ) -> Result<Reply<Value>, Error> {
        let mut merged: Option<Usage> = None;
        let mut empty = 0;
        loop {
            let mut reply = match self.send(req, allow, post).await {
                Ok(reply) => reply,
                Err(error) => return Err(error),
            };
            if !reply.calls.is_empty() || !reply.text.trim().is_empty() {
                if let Some(usage) = &mut merged {
                    add_usage(usage, reply.usage);
                    reply.usage = *usage;
                }
                return Ok(reply);
            }
            match &mut merged {
                Some(usage) => add_usage(usage, reply.usage),
                slot => *slot = Some(reply.usage),
            }
            if empty >= 2 {
                reply.usage = merged.unwrap();
                return Ok(reply);
            }
            empty += 1;
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
    async fn complete_with(
        &mut self,
        req: Request<'_, Value>,
        mut allow: impl FnMut(usize) -> bool,
        mut post: impl AsyncFnMut(reqwest::Request) -> Result<reqwest::Response, Error>,
    ) -> Result<Reply<Value>, Error> {
        let observer = self.requests.clone();
        let mut retry = false;
        let mut allow = |bytes| {
            if !allow(bytes) {
                return false;
            }
            if let Some(obs) = &observer {
                obs(RequestEvent::Started { retry });
            }
            retry = true;
            true
        };
        self.send_reply(&req, &mut allow, &mut post).await
    }
    async fn receive(&self, response: reqwest::Response) -> Result<Reply<Value>, Error> {
        let status = response.status();
        let retry_after_ms = response
            .headers()
            .get("retry-after")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse::<u64>().ok())
            .map(|seconds| seconds.saturating_mul(1000));
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            let body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            return Err(classify_http_error(
                self.provider,
                status,
                body,
                retry_after_ms,
            ));
        }
        let mut chunks = response.bytes_stream();
        let mut decoder = stream::Decoder::with_observer(self.provider, self.observer.clone());
        let mut reporting = self.requests.as_ref();
        let mut deadline = tokio::time::Instant::now() + self.stall_timeout;
        loop {
            let next = tokio::select! {
                _ = tokio::time::sleep_until(deadline) => {
                    return Err(Error::Interrupted(TransportFailure::Timeout));
                }
                chunk = chunks.next() => chunk,
            };
            let Some(chunk) = next else {
                return Err(Error::Incomplete);
            };
            let bytes = chunk
                .map_err(|error| Error::Interrupted(TransportFailure::from_reqwest(&error)))?;
            let decoded = decoder.push(&bytes);
            if decoder.active {
                decoder.active = false;
                deadline = tokio::time::Instant::now() + self.stall_timeout;
            }
            // A terminal usage record can arrive before [DONE] or accompany
            // an unusable reply. Report it once even if a retry follows.
            if let Some(usage) = decoder
                .reported
                .or_else(|| decoded.as_ref().ok()?.as_ref().map(|r| r.usage))
                && let Some(observer) = reporting.take()
            {
                observer(RequestEvent::Reported(usage));
            }
            if let Some(reply) = decoded? {
                return Ok(reply);
            }
        }
    }
}

fn is_context_limit_body(body: &Value) -> bool {
    if let Some(code) = body["error"]["code"].as_str()
        && code.eq_ignore_ascii_case("context_length_exceeded")
    {
        return true;
    }
    let mut parts = Vec::new();
    for value in [
        body["error"]["code"].as_str(),
        body["error"]["type"].as_str(),
        body["error"]["message"].as_str(),
        body["message"].as_str(),
        body["type"].as_str(),
    ]
    .into_iter()
    .flatten()
    {
        parts.push(value);
    }
    let joined = parts.join(" ").to_ascii_lowercase();
    [
        "context_length",
        "context length",
        "context window",
        "maximum context",
        "prompt is too long",
        "input is too long",
        "too many tokens",
        "request too large",
    ]
    .iter()
    .any(|needle| joined.contains(needle))
        && body["usage"].is_null()
        && body["output"].is_null()
        && body["choices"].is_null()
}

fn classify_http_error(
    _provider: Provider,
    status: StatusCode,
    body: Value,
    retry_after_ms: Option<u64>,
) -> Error {
    let joined = body.to_string().to_ascii_lowercase();
    let quota_exhausted = [
        "insufficient_quota",
        "credit_balance_exhausted",
        "billing",
        "quota_exceeded",
    ]
    .iter()
    .any(|needle| joined.contains(needle));
    if status == StatusCode::TOO_MANY_REQUESTS {
        return Error::RateLimited {
            retry_after_ms,
            quota_exhausted,
        };
    }
    if status.is_server_error() || status == StatusCode::REQUEST_TIMEOUT {
        return Error::Overloaded(status);
    }
    if matches!(
        status,
        StatusCode::BAD_REQUEST | StatusCode::PAYLOAD_TOO_LARGE | StatusCode::UNPROCESSABLE_ENTITY
    ) && is_context_limit_body(&body)
    {
        return Error::ContextLimit;
    }
    Error::Http(status)
}

#[cfg(test)]
mod endpoint_url_tests {
    use super::*;

    #[test]
    fn endpoint_base_allows_only_https_or_exact_loopback_http() {
        for allowed in [
            "https://api.example.com/v1",
            "http://127.0.0.1:11434/v1",
            "http://localhost:11434/v1",
            "http://[::1]:11434/v1",
        ] {
            assert!(valid_endpoint_url(allowed), "{allowed}");
            assert!(
                Client::anonymous(Provider::Chat, "fixture")
                    .unwrap()
                    .with_api_base(allowed)
                    .is_ok()
            );
        }
        for rejected in [
            "",
            "http://127.0.0.1.evil.test/v1",
            "http://localhost.evil.test/v1",
            "http://localhost@evil.test/v1",
            "http://127.0.0.1@evil.test/v1",
            "http://127.0.0.1:80@evil.test/v1",
            "https://user:pass@example.com/v1",
            "https://example.com/v1?key=secret",
            "https://example.com/v1#fragment",
            "https://example.com\\@evil.test/v1",
            "ftp://127.0.0.1/v1",
        ] {
            assert!(!valid_endpoint_url(rejected), "{rejected}");
            assert!(
                Client::anonymous(Provider::Chat, "fixture")
                    .unwrap()
                    .with_api_base(rejected)
                    .is_err(),
                "{rejected}"
            );
        }
    }
}

#[cfg(test)]
mod output_limit_tests {
    use super::*;

    fn body(client: &Client) -> Value {
        let req = Request {
            prompt: "hello",
            history: &[],
            action: None,
            images: &[],
        };
        let request = client.prepare(&req).unwrap();
        serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap()
    }

    #[test]
    fn ordinary_turns_leave_output_length_to_the_provider() {
        let chat = Client::anonymous(Provider::Chat, "fixture-chat")
            .unwrap()
            .with_api_base("http://127.0.0.1:1/v1")
            .unwrap();
        assert!(body(&chat).get("max_tokens").is_none());
        let deepseek = Client::anonymous(Provider::DeepSeek, "deepseek-flash").unwrap();
        assert!(body(&deepseek).get("max_tokens").is_none());
        let gpt = Client::anonymous(Provider::Gpt, "gpt-fixture").unwrap();
        assert!(body(&gpt).get("max_output_tokens").is_none());
        let anthropic = Client::anonymous(Provider::Anthropic, "claude-fixture").unwrap();
        assert_eq!(body(&anthropic)["max_tokens"], 64_000);
    }

    #[test]
    fn explicit_output_ceiling_is_sent_for_bounded_requests() {
        let gpt = Client::anonymous(Provider::Gpt, "gpt-fixture")
            .unwrap()
            .with_output_limit(8_192);
        assert_eq!(body(&gpt)["max_output_tokens"], 8_192);
        let anthropic = Client::anonymous(Provider::Anthropic, "claude-fixture")
            .unwrap()
            .with_output_limit(8_192);
        assert_eq!(body(&anthropic)["max_tokens"], 8_192);
    }
}

#[cfg(test)]
mod reasoning_tests {
    use super::*;

    #[test]
    fn responses_preserves_catalog_efforts_and_omits_unsupported_reasoning() {
        let req = Request {
            prompt: "test",
            history: &[],
            action: None,
            images: &[],
        };
        for level in [
            Some("low"),
            Some("xhigh"),
            Some("max"),
            Some("ultra"),
            Some("persistent"),
            None,
        ] {
            let effort = level
                .map(|e| Reasoning::Custom(e.to_owned()))
                .unwrap_or(Reasoning::ModelDefault);
            let client = Client::new_for(Provider::Gpt, "gpt-fixture", "fixture")
                .unwrap()
                .with_reasoning(effort);
            let request = client.prepare(&req).unwrap();
            let body: Value =
                serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
            assert_eq!(body["model"], "gpt-fixture");
            assert_eq!(body["reasoning"]["effort"].as_str(), level);
            assert_eq!(body.get("reasoning").is_some(), level.is_some());
            assert_eq!(body["store"], false);
            assert_eq!(body["stream"], true);
        }
    }
}

#[cfg(test)]
mod transport_tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn read_request(stream: &mut tokio::net::TcpStream) -> String {
        let mut buf = vec![0u8; 65536];
        let mut data = Vec::new();
        loop {
            let n = stream.read(&mut buf).await.unwrap_or(0);
            if n == 0 {
                break;
            }
            data.extend_from_slice(&buf[..n]);
            if let Some(pos) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&data[..pos]).to_ascii_lowercase();
                let length = headers
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length:"))
                    .and_then(|value| value.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                if data.len() >= pos + 4 + length {
                    return String::from_utf8_lossy(&data).into_owned();
                }
            }
        }
        String::from_utf8_lossy(&data).into_owned()
    }

    fn response(status: &str, headers: &str, body: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    fn completed(text: &str) -> String {
        let response = json!({
            "status": "completed",
            "output": [{
                "type": "message",
                "role": "assistant",
                "content": [{"type": "output_text", "text": text}]
            }],
            "usage": {"input_tokens": 3, "output_tokens": 1}
        });
        format!(
            "data: {}\n\n",
            json!({"type": "response.completed", "response": response})
        )
    }

    async fn client(base: &str) -> Client {
        Client::anonymous(Provider::Gpt, "gpt-fixture")
            .unwrap()
            .with_api_base(base)
            .unwrap()
            .with_retry_policy(2, 0, 5_000)
    }

    fn request() -> Request<'static, Value> {
        Request {
            prompt: "hello",
            history: &[],
            action: None,
            images: &[],
        }
    }

    #[tokio::test]
    async fn rate_limit_honors_retry_after_and_retries_bounded() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            for attempt in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let _ = read_request(&mut stream).await;
                let packet = if attempt == 0 {
                    response(
                        "429 Too Many Requests",
                        "Retry-After: 0\r\n",
                        "{\"error\":{\"type\":\"rate_limit_error\"}}",
                    )
                } else {
                    response("200 OK", "", &completed("ok"))
                };
                stream.write_all(&packet).await.unwrap();
            }
        });
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        let mut c = client(&base)
            .await
            .with_request_observer(move |event| sink.lock().unwrap().push(event));
        let reply = c.complete(request()).await.unwrap();
        assert_eq!(reply.text, "ok");
        server.await.unwrap();
        let events = seen.lock().unwrap().clone();
        assert!(
            events
                .iter()
                .any(|e| matches!(e, RequestEvent::RetryScheduled { .. }))
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, RequestEvent::Started { retry: true }))
        );
    }

    #[tokio::test]
    async fn quota_exhaustion_is_not_retried() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = read_request(&mut stream).await;
            let packet = response(
                "429 Too Many Requests",
                "Retry-After: 0\r\n",
                "{\"error\":{\"code\":\"insufficient_quota\",\"message\":\"credit_balance_exhausted\"}}",
            );
            stream.write_all(&packet).await.unwrap();
            tokio::time::sleep(Duration::from_millis(120)).await;
        });
        let mut c = client(&base).await;
        let result = c.complete(request()).await;
        assert!(matches!(
            result,
            Err(Error::RateLimited {
                retry_after_ms: Some(0),
                quota_exhausted: true,
            })
        ));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn heartbeat_comments_do_not_reset_stall_timeout() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = read_request(&mut stream).await;
            let head =
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
            stream.write_all(head.as_bytes()).await.unwrap();
            for _ in 0..5 {
                if stream.write_all(b": keep-alive\n\n").await.is_err() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(40)).await;
            }
        });
        let mut c = client(&base)
            .await
            .with_retry_policy(0, 0, 0)
            .with_stall_timeout(Duration::from_millis(120));
        let started = std::time::Instant::now();
        let result = c.complete(request()).await;
        assert!(matches!(
            result,
            Err(Error::Interrupted(TransportFailure::Timeout))
        ));
        assert!(started.elapsed() < Duration::from_secs(2));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn output_limit_is_not_retried() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = read_request(&mut stream).await;
            let incomplete = json!({
                "status": "incomplete",
                "incomplete_details": {"reason": "max_output_tokens"},
                "output": [],
                "usage": {"input_tokens": 3, "output_tokens": 5}
            });
            let body = format!(
                "data: {}\n\n",
                json!({"type": "response.incomplete", "response": incomplete})
            );
            stream
                .write_all(&response("200 OK", "", &body))
                .await
                .unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
        });
        let mut c = client(&base).await;
        assert!(matches!(
            c.complete(request()).await,
            Err(Error::OutputLimit)
        ));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn budget_refusal_never_returns_the_previous_empty_reply() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = read_request(&mut stream).await;
            stream
                .write_all(&response("200 OK", "", &completed("")))
                .await
                .unwrap();
        });
        let mut c = client(&base).await;
        let mut admitted = 0;
        let result = c
            .complete_if(request(), move |_| {
                admitted += 1;
                admitted == 1
            })
            .await;
        assert!(matches!(result, Err(Error::NotSent)));
        server.await.unwrap();
    }
}
