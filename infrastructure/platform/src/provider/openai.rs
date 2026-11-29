//! Adapter for OpenAI-compatible endpoints.
//!
//! loop speaks Anthropic's dialect; this file is the entire translation between the two
//! wire formats — both directions are pure functions, and the compiler keeps fields aligned.
//!
//! Gemini thinking models attach `thought_signature` to tool_call; the next turn must pass
//! it back verbatim or 400. It goes into `ContentBlock::ToolUse`'s `extra` field, shuttled
//! here between `extra_content` and `extra` — other wires never see it.

use std::collections::BTreeMap;
use std::time::Duration;

use futures_util::StreamExt;
use reqwest::Client as HttpClient;
use serde_json::{Value, json};

use crate::provider::{
    ContentBlock, CreateRequest, CreateResponse, Provider, ProviderError, Role, StopReason,
    TextSink, Usage, sse,
};

pub(crate) const DEFAULT_BASE: &str = "https://api.openai.com/v1";

pub struct Client {
    http: HttpClient,
    base_url: String,
    api_key: String,
    /// Max retries on rate limits / transient faults (`JEEVES_LLM_RETRIES`).
    max_retries: u32,
    reasoning_content: bool,
    retry_legacy_token_limit: bool,
}

impl Client {
    pub fn new(api_key: &str, base_url: Option<&str>, timeout: Duration, max_retries: u32) -> Self {
        let http = reqwest::Client::builder()
            .timeout(timeout)
            .retry(reqwest::retry::never())
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("build HTTP client");
        Self::with_http(api_key, base_url, http, max_retries)
    }
    pub(crate) fn with_http(
        api_key: &str,
        base_url: Option<&str>,
        http: reqwest::Client,
        max_retries: u32,
    ) -> Self {
        Self {
            http,
            base_url: base_url
                .unwrap_or(DEFAULT_BASE)
                .trim_end_matches('/')
                .to_string(),
            api_key: api_key.to_string(),
            max_retries,
            reasoning_content: false,
            retry_legacy_token_limit: true,
        }
    }

    /// DeepSeek thinking requires the field even on legacy text-only history.
    pub fn with_reasoning_content(mut self, enabled: bool) -> Self {
        self.reasoning_content = enabled;
        self
    }
    pub(crate) fn with_token_limit_retry(mut self, enabled: bool) -> Self {
        self.retry_legacy_token_limit = enabled;
        self
    }

    fn body(&self, request: &CreateRequest) -> Value {
        let mut body = to_openai(request);
        if self.reasoning_content
            && let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut)
        {
            for message in messages {
                if message.get("role").and_then(Value::as_str) == Some("assistant")
                    && message.get("reasoning_content").is_none()
                {
                    message["reasoning_content"] = json!("");
                }
            }
        }
        body
    }

    /// Attach the key to a request — unless there is none. Local endpoints (Ollama /
    /// LM Studio / vLLM) need no key: an empty `Authorization: Bearer ` header is worse
    /// than none — some gateways answer 401 instead of "ignoring" it.
    fn authed(&self, builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if self.api_key.is_empty() {
            builder
        } else {
            builder.bearer_auth(&self.api_key)
        }
    }

    /// Send one request (retrying on rate limits / transient faults); returns the response
    /// **with its body unread** — the streaming path reads it on its own.
    async fn send(&self, body: &Value) -> Result<reqwest::Response, ProviderError> {
        let url = format!("{}/chat/completions", self.base_url);
        crate::provider::retry::with_retries(self.max_retries, || async {
            Ok(self.authed(self.http.post(&url)).json(body).send().await?)
        })
        .await
    }

    /// Wrapper for one-shot calls: reads the body as text (non-2xx already became an error in `send`).
    async fn post(&self, body: &Value) -> Result<String, ProviderError> {
        let response = self.send(body).await?;
        response.text().await.map_err(ProviderError::from)
    }
}

impl Provider for Client {
    fn create(
        &self,
        request: CreateRequest,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<CreateResponse, ProviderError>> + Send + '_>,
    > {
        Box::pin(self.create_inner(request))
    }

    fn stream(
        &self,
        request: CreateRequest,
        on_text: TextSink,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<CreateResponse, ProviderError>> + Send + '_>,
    > {
        Box::pin(crate::provider::retry::stream_with_retries(
            self.max_retries,
            on_text,
            move |sink| self.stream_inner(request.clone(), sink),
        ))
    }
}

impl Client {
    async fn create_inner(&self, request: CreateRequest) -> Result<CreateResponse, ProviderError> {
        crate::provider::reject_responses_continuation(&request)?;
        let body = self.body(&request);
        let text = match self.post(&body).await {
            Ok(text) => text,
            Err(ProviderError::Http {
                status: 400,
                body: why,
                ..
            }) if self.retry_legacy_token_limit
                && body.get("max_completion_tokens").is_some()
                && (why.contains("max_completion_tokens") || why.contains("max_tokens")) =>
            {
                let mut retry = body.clone();
                retry["max_tokens"] = retry["max_completion_tokens"].take();
                self.post(&retry).await?
            }
            Err(e) => return Err(e),
        };
        from_openai(&text)
    }

    /// SSE streaming. Tool-call arguments arrive in fragments by index, parsed once complete.
    /// `include_usage` makes the last chunk carry usage — without it streaming has no token
    /// counts, and the cost on a trace would read 0.
    async fn stream_inner(
        &self,
        request: CreateRequest,
        on_text: TextSink,
    ) -> Result<CreateResponse, ProviderError> {
        crate::provider::reject_responses_continuation(&request)?;
        let mut body = self.body(&request);
        body["stream"] = json!(true);
        body["stream_options"] = json!({ "include_usage": true });

        let response = self.send(&body).await?;

        let mut tools: BTreeMap<i64, PartialCall> = BTreeMap::new();
        let mut text = String::new();
        let mut reasoning = String::new();
        let mut usage = Usage {
            incomplete: true,
            ..Usage::default()
        };
        let mut finish_reason: Option<String> = None;
        let mut saw_done = false;

        let mut events = Box::pin(sse::data_lines(Box::pin(response.bytes_stream())));
        while let Some(item) = events.as_mut().next().await {
            let data = item?;
            if data.trim() == "[DONE]" {
                saw_done = true;
                break;
            }
            let value: Value = serde_json::from_str(&data)
                .map_err(|e| ProviderError::Parse(format!("the SSE payload is not JSON: {e}")))?;

            if let Some(u) = value.get("usage")
                && !u.is_null()
            {
                usage.incomplete = !reported_usage(u);
                usage.input_tokens = u.get("prompt_tokens").and_then(|v| v.as_i64()).unwrap_or(0);
                usage.output_tokens = u
                    .get("completion_tokens")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                usage.cache_read_input_tokens = u
                    .pointer("/prompt_tokens_details/cached_tokens")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                usage.prompt_tokens = usage.input_tokens;
            }

            let Some(choice) = value
                .get("choices")
                .and_then(|c| c.as_array())
                .and_then(|a| a.first())
            else {
                continue;
            };
            if let Some(reason) = choice.get("finish_reason").and_then(|v| v.as_str()) {
                finish_reason = Some(reason.to_string());
            }

            let delta = choice.get("delta").cloned().unwrap_or(Value::Null);
            if let Some(piece) = delta.get("reasoning_content").and_then(Value::as_str) {
                reasoning.push_str(piece);
            }
            if let Some(piece) = delta.get("content").and_then(|v| v.as_str())
                && !piece.is_empty()
            {
                text.push_str(piece);
                on_text(piece);
            }
            if let Some(calls) = delta.get("tool_calls").and_then(|v| v.as_array()) {
                for call in calls {
                    let index = call.get("index").and_then(|v| v.as_i64()).unwrap_or(0);
                    let entry = tools.entry(index).or_default();
                    if let Some(id) = call.get("id").and_then(|v| v.as_str()) {
                        entry.id = id.to_string();
                    }
                    if let Some(name) = call.pointer("/function/name").and_then(|v| v.as_str()) {
                        entry.name = name.to_string();
                    }
                    if let Some(args) = call.pointer("/function/arguments").and_then(|v| v.as_str())
                    {
                        entry.arguments.push_str(args);
                    }
                    if let Some(extra) = call.get("extra_content") {
                        entry.extra = Some(extra.clone());
                    }
                }
            }
        }

        if finish_reason.is_none() && !saw_done {
            return Err(ProviderError::Incomplete(
                "Chat Completions stream ended before completion".into(),
            ));
        }
        let mut content = Vec::new();
        if !reasoning.is_empty() {
            content.push(ContentBlock::OpenAiReasoning { text: reasoning });
        }
        if !text.is_empty() {
            content.push(ContentBlock::Text { text });
        }
        for (_, call) in std::mem::take(&mut tools) {
            let input = crate::provider::tool_input(&call.arguments);
            content.push(ContentBlock::ToolUse {
                id: call.id,
                name: call.name,
                input,
                extra: call.extra,
            });
        }

        let stop_reason = match finish_reason.as_deref() {
            Some("tool_calls") | Some("function_call") => StopReason::ToolUse,
            Some("length") | Some("max_tokens") => StopReason::MaxTokens,
            Some("stop") => StopReason::EndTurn,
            _ if !tools.is_empty() => StopReason::ToolUse,
            _ => StopReason::EndTurn,
        };

        Ok(CreateResponse {
            stop_reason,
            usage,
            content,
        })
    }
}

/// A tool call as accumulated during streaming, before completion. Arguments arrive in
/// fragments; `arguments` must be appended all the way to the end before parsing.
#[derive(Default)]
struct PartialCall {
    id: String,
    name: String,
    arguments: String,
    extra: Option<Value>,
}

/// Anthropic shape → OpenAI shape.
pub fn to_openai(request: &CreateRequest) -> Value {
    let mut messages: Vec<Value> = Vec::new();
    if let Some(system) = request.system_text() {
        messages.push(json!({ "role": "system", "content": system }));
    }

    for message in &request.messages {
        match message.role {
            Role::Assistant => {
                let text = message.text();
                let calls: Vec<Value> = message
                    .content
                    .iter()
                    .filter_map(|b| match b {
                        ContentBlock::ToolUse {
                            id,
                            name,
                            input,
                            extra,
                        } => {
                            let mut call = json!({
                                "id": id,
                                "type": "function",
                                "function": {
                                    "name": name,
                                    "arguments": serde_json::to_string(input).unwrap_or_default(),
                                },
                            });
                            if let Some(extra) = extra {
                                call["extra_content"] = extra.clone();
                            }
                            Some(call)
                        }
                        _ => None,
                    })
                    .collect();
                let mut entry = json!({ "role": "assistant" });
                entry["content"] = if text.is_empty() {
                    Value::Null
                } else {
                    json!(text)
                };
                if !calls.is_empty() {
                    entry["tool_calls"] = json!(calls);
                }
                let reasoning = message
                    .content
                    .iter()
                    .filter_map(|block| match block {
                        ContentBlock::OpenAiReasoning { text } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<String>();
                if !reasoning.is_empty() {
                    entry["reasoning_content"] = json!(reasoning);
                }
                messages.push(entry);
            }
            Role::User => {
                let has_tool_results = message
                    .content
                    .iter()
                    .any(|b| matches!(b, ContentBlock::ToolResult { .. }));
                if has_tool_results {
                    for block in &message.content {
                        if let ContentBlock::ToolResult {
                            tool_use_id,
                            content,
                        } = block
                        {
                            messages.push(json!({
                                "role": "tool",
                                "tool_call_id": tool_use_id,
                                "content": content,
                            }));
                        }
                    }
                } else {
                    let text = message.text();
                    let images: Vec<&ContentBlock> = message
                        .content
                        .iter()
                        .filter(|b| matches!(b, ContentBlock::Image { .. }))
                        .collect();
                    if !images.is_empty() {
                        let mut parts: Vec<Value> = Vec::new();
                        if !text.is_empty() {
                            parts.push(json!({ "type": "text", "text": text }));
                        }
                        for image in images {
                            let ContentBlock::Image { media_type, data } = image else {
                                continue;
                            };
                            parts.push(json!({
                                "type": "image_url",
                                "image_url": {
                                    "url": format!("data:{media_type};base64,{data}"),
                                },
                            }));
                        }
                        messages.push(json!({ "role": "user", "content": parts }));
                    } else if !text.is_empty() {
                        messages.push(json!({ "role": "user", "content": text }));
                    }
                }
            }
        }
    }

    let mut body = json!({
        "model": request.model,
        "max_completion_tokens": request.max_tokens,
        "messages": messages,
    });
    if !request.tools.is_empty() {
        body["tools"] = json!(
            request
                .tools
                .iter()
                .map(|t| json!({
                    "type": "function",
                    "function": {
                        "name": t.name,
                        "description": t.description,
                        "parameters": t.input_schema,
                    },
                }))
                .collect::<Vec<_>>()
        );
    }
    body
}

fn reported_usage(value: &Value) -> bool {
    ["prompt_tokens", "completion_tokens"].iter().all(|field| {
        value[field]
            .as_u64()
            .and_then(|n| i64::try_from(n).ok())
            .is_some()
    })
}

/// OpenAI shape → Anthropic shape.
pub fn from_openai(text: &str) -> Result<CreateResponse, ProviderError> {
    let value: Value = serde_json::from_str(text)
        .map_err(|e| ProviderError::Parse(format!("the response is not valid JSON: {e}")))?;

    if let Some(error) = value.get("error") {
        return Err(ProviderError::Api(error.to_string()));
    }
    let choice = value
        .get("choices")
        .and_then(|c| c.as_array())
        .and_then(|a| a.first())
        .ok_or_else(|| ProviderError::Api("the response has no choices".to_string()))?;
    let message = choice
        .get("message")
        .ok_or_else(|| ProviderError::Api("the choice has no message".to_string()))?;

    let mut content = Vec::new();
    if let Some(reasoning) = message
        .get("reasoning_content")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
    {
        content.push(ContentBlock::OpenAiReasoning {
            text: reasoning.into(),
        });
    }

    if let Some(text) = message.get("content").and_then(|c| c.as_str())
        && !text.is_empty()
    {
        content.push(ContentBlock::Text {
            text: text.to_string(),
        });
    }

    let mut tool_calls = 0;
    if let Some(calls) = message.get("tool_calls").and_then(|c| c.as_array()) {
        for call in calls {
            let id = call
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let name = call
                .pointer("/function/name")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let input = crate::provider::tool_input_value(
                call.pointer("/function/arguments")
                    .cloned()
                    .unwrap_or(Value::Null),
            );
            let extra = call.get("extra_content").cloned();
            content.push(ContentBlock::ToolUse {
                id,
                name,
                input,
                extra,
            });
            tool_calls += 1;
        }
    }

    let usage = Usage {
        incomplete: !reported_usage(&value["usage"]),
        input_tokens: value
            .pointer("/usage/prompt_tokens")
            .and_then(|v| v.as_i64())
            .unwrap_or(0),
        output_tokens: value
            .pointer("/usage/completion_tokens")
            .and_then(|v| v.as_i64())
            .unwrap_or(0),
        cache_read_input_tokens: value
            .pointer("/usage/prompt_tokens_details/cached_tokens")
            .and_then(|v| v.as_i64())
            .unwrap_or(0),
        cache_creation_input_tokens: 0,
        prompt_tokens: 0,
    };
    let usage = Usage {
        prompt_tokens: usage.input_tokens,
        ..usage
    };

    let stop_reason = match choice.get("finish_reason").and_then(Value::as_str) {
        Some("length" | "max_tokens") => StopReason::MaxTokens,
        _ if tool_calls > 0 => StopReason::ToolUse,
        _ => StopReason::EndTurn,
    };
    Ok(CreateResponse {
        stop_reason,
        usage,
        content,
    })
}
