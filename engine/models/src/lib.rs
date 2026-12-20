//! Two explicit, stateless provider routes. The caller supplies the model and credentials.
mod anthropic;
mod chat;
mod gpt;
mod history;
mod transport;
pub use history::{set_call_argument, set_reply_text};
pub use transport::TransportFailure;
pub(crate) mod stream;
use futures_util::StreamExt;
use jeeves_kernel::{Call, Exchange, Model, Reply, Request, Usage};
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

/// Per HTTP attempt. Only accepted requests are counted; credentials, prompts
/// and raw response text are never provided to the observer.
#[derive(Clone, Copy, Debug)]
pub enum RequestEvent {
    Started { retry: bool },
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
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Reasoning {
    Low,
    #[default]
    Medium,
    High,
}
impl Reasoning {
    fn wire(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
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
    #[error("provider rejected input exceeding its context window")]
    ContextLimit,
    #[error("model output interrupted or incomplete")]
    Incomplete,
    #[error("model declined the request")]
    Refused,
    #[error("invalid model response")]
    InvalidResponse,
}
struct Preview {
    shorten: fn(&str) -> Option<String>,
    prefix: Option<(usize, u64)>,
}
impl Clone for Preview {
    fn clone(&self) -> Self {
        Self {
            shorten: self.shorten,
            prefix: None,
        }
    }
}
// This fingerprint is only an optimization hint. No receipt or native state
// is cached here. A changed view, new run or cloned client starts in full.
fn fingerprint(req: &Request<'_, Value>, n: usize) -> Option<u64> {
    let mut hash = DefaultHasher::new();
    req.prompt.hash(&mut hash);
    for group in req.history.get(..n)? {
        group.reply.state.hash(&mut hash);
        for obs in &group.observations {
            obs.id.hash(&mut hash);
            obs.output.hash(&mut hash);
        }
    }
    Some(hash.finish())
}
impl Preview {
    fn reduce(&mut self, req: &Request<'_, Value>) -> Option<Vec<Exchange<Value>>> {
        let latest = req
            .history
            .iter()
            .rposition(|g| !g.reply.calls.is_empty())?;
        let mut view = req.history.to_vec();
        let mut changed = false;
        for group in &mut view[..latest] {
            let calls = &group.reply.calls;
            let results = &mut group.observations;
            if calls.is_empty()
                || calls.len() != results.len()
                || calls.iter().zip(results.iter()).any(|(c, o)| c.id != o.id)
            {
                continue;
            }
            // The environment can protect an entire mixed group by declining
            // even one preview. Preserve every original pairing and position.
            let previews: Option<Vec<_>> =
                results.iter().map(|o| (self.shorten)(&o.output)).collect();
            if let Some(previews) = previews {
                for (o, text) in results.iter_mut().zip(previews) {
                    if !text.is_empty() && text.len() < o.output.len() {
                        o.output = text;
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            return None;
        }
        self.prefix = Some((view.len(), fingerprint(req, view.len())?));
        Some(view)
    }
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
    preview: Option<Preview>,
    prompt_cache_key: Option<String>,
    api_base: Option<String>,
    extra_headers: Vec<(String, String)>,
    observer: Option<DeltaObserver>,
    requests: Option<Arc<dyn Fn(RequestEvent) + Send + Sync>>,
    output_limit: Option<u32>,
}
impl Client {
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
        if token.is_empty() || token.contains(char::is_whitespace) {
            return Err(Error::Configuration);
        }
        let mut auth = if provider == Provider::Anthropic {
            HeaderValue::from_str(token)
        } else {
            HeaderValue::from_str(&format!("Bearer {token}"))
        }
        .map_err(|_| Error::Configuration)?;
        auth.set_sensitive(true);
        let mut client = Self::anonymous(provider, model)?;
        client.auth = Some(auth);
        Ok(client)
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
            preview: None,
            prompt_cache_key: None,
            api_base: None,
            extra_headers: Vec::new(),
            observer: None,
            requests: None,
            output_limit: None,
        })
    }

    /// Opt in to a per-request output ceiling. Leave ordinary turns unchanged.
    pub fn with_output_limit(mut self, tokens: u32) -> Self {
        self.output_limit = Some(tokens);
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
        if base.is_empty() {
            return Err(Error::Configuration);
        }
        let loopback = base.starts_with("http://127.0.0.1")
            || base.starts_with("http://localhost")
            || base.starts_with("http://[::1]");
        if !base.starts_with("https://") && !loopback {
            return Err(Error::Configuration);
        }
        self.http = reqwest::Client::builder()
            .https_only(!loopback)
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
        if let Some(p) = &mut self.preview {
            p.prefix = None;
        }
        self
    }
    /// Keep the contract separate from workspace and turn guidance so each
    /// provider can place the changing sections after reusable input.
    pub fn with_instruction_sections(
        self,
        contract: String,
        workspace: String,
        communication: String,
    ) -> Self {
        let (prefix, current) = match self.provider {
            Provider::DeepSeek => (contract, join_instructions(workspace, communication)),
            Provider::Gpt if gpt::instructions_follow_input(&self.model) => {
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
    /// Opt in for this environment only. None protects a whole group, unchanged
    /// text allows shortening its siblings. Never invent a missing log reference.
    pub fn with_overflow_preview(mut self, shorten: fn(&str) -> Option<String>) -> Self {
        self.preview = Some(Preview {
            shorten,
            prefix: None,
        });
        self
    }
    fn prepare(&self, req: &Request<'_, Value>) -> Result<reqwest::Request, Error> {
        let (url, mut body) = match self.provider {
            Provider::DeepSeek => {
                let mut body = chat::encode(&self.model, Some(self.effort.wire()), req);
                let messages = body["messages"]
                    .as_array_mut()
                    .ok_or(Error::Configuration)?;
                let leading = match &self.instruction_prefix {
                    // Flash's official endpoint supports mid-conversation system messages.
                    // Keep compatible gateways on the leading-message layout.
                    Some(prefix)
                        if self.model == "deepseek-flash"
                            && matches!(
                                self.api_base.as_deref(),
                                None | Some(
                                    "https://api.deepseek.com" | "https://api.deepseek.com/v1"
                                )
                            ) =>
                    {
                        if !self.instructions.is_empty() {
                            chat::insert_turn_system_message(messages, &self.instructions)?;
                        }
                        Cow::Borrowed(prefix.as_str())
                    }
                    Some(prefix) => {
                        Cow::Owned(join_instructions(prefix.clone(), self.instructions.clone()))
                    }
                    None => Cow::Borrowed(self.instructions.as_str()),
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
                (
                    self.endpoint("/responses", "https://api.openai.com/v1/responses"),
                    body,
                )
            }
            Provider::Chat => {
                if self.api_base.is_none() {
                    return Err(Error::Configuration);
                }
                let mut body = chat::encode(&self.model, None, req);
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
                anthropic::encode(&self.model, &self.instructions, req),
            ),
        };

        if let Some(limit) = self.output_limit {
            let field = match self.provider {
                Provider::Gpt => "max_output_tokens",
                Provider::Chat | Provider::DeepSeek | Provider::Anthropic => "max_tokens",
            };
            body[field] = limit.into();
        }
        let mut builder = self.http.post(&url);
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
        builder
            .json(&body)
            .build()
            .map_err(|_| Error::Configuration)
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
            .complete_if(req, |_| {
                pending.clear();
                true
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
        let mut attempt = 0;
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
            match outcome {
                Err(Error::Transport(_) | Error::Interrupted(_) | Error::Incomplete)
                    if attempt < 2 =>
                {
                    attempt += 1;
                    tokio::time::sleep(Duration::from_millis(250 * (1 << (attempt - 1)))).await;
                }
                other => return other,
            }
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
        let mut last: Option<Reply<Value>> = None;
        loop {
            let mut reply = match self.send(req, allow, post).await {
                Ok(reply) => reply,
                Err(Error::NotSent) if last.is_some() => {
                    let mut reply = last.take().unwrap();
                    if let Some(usage) = merged {
                        reply.usage = usage;
                    }
                    return Ok(reply);
                }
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
            last = Some(reply);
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
        let continuing = self
            .preview
            .as_mut()
            .and_then(|p| p.prefix.take())
            .is_some_and(|(n, key)| fingerprint(&req, n) == Some(key));
        if !continuing {
            match self.send_reply(&req, &mut allow, &mut post).await {
                Err(Error::ContextLimit) if self.preview.is_some() => {}
                other => return other,
            }
        }
        let view = self
            .preview
            .as_mut()
            .and_then(|p| p.reduce(&req))
            .ok_or(Error::ContextLimit)?;
        self.send_reply(
            &Request {
                history: &view,
                ..req
            },
            &mut allow,
            &mut post,
        )
        .await
    }
    async fn receive(&self, response: reqwest::Response) -> Result<Reply<Value>, Error> {
        // Only a pre-generation rejection can authorize another request. Never
        // infer it from a free-text message, an SSE event or a dropped stream.
        if response.status() == StatusCode::BAD_REQUEST {
            let error = response.json::<Value>().await.map_err(|error| {
                if error.is_timeout() || error.is_body() {
                    Error::Interrupted(TransportFailure::from_reqwest(&error))
                } else {
                    Error::Http(StatusCode::BAD_REQUEST)
                }
            })?;
            return Err(
                if error["error"]["code"] == "context_length_exceeded"
                    && error["usage"].is_null()
                    && error["output"].is_null()
                    && error["choices"].is_null()
                {
                    Error::ContextLimit
                } else {
                    Error::Http(StatusCode::BAD_REQUEST)
                },
            );
        }
        if !response.status().is_success() {
            return Err(Error::Http(response.status()));
        }
        let mut chunks = response.bytes_stream();
        let mut decoder = stream::Decoder::with_observer(self.provider, self.observer.clone());
        let mut reporting = self.requests.as_ref();
        while let Some(chunk) = chunks.next().await {
            let bytes = chunk
                .map_err(|error| Error::Interrupted(TransportFailure::from_reqwest(&error)))?;
            let decoded = decoder.push(&bytes);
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
        Err(Error::Incomplete)
    }
}
