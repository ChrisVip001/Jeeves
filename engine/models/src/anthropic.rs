//! Anthropic Messages API encoding and streaming decoder for the shared kernel.
use super::{Call, Delta, Error, Reply, Request, Usage, image_data};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) struct Options<'a> {
    pub max_tokens: u32,
    pub effort: Option<&'a str>,
    pub cache: bool,
}

fn user_content(text: &str, images: &[String]) -> Value {
    let valid: Vec<&String> = images
        .iter()
        .filter(|image| image_data(image).is_some())
        .collect();
    if valid.is_empty() {
        return Value::String(text.to_owned());
    }
    let mut content = Vec::new();
    for image in valid {
        if let Some((mime, data)) = image_data(image) {
            content.push(json!({
                "type": "image",
                "source": {"type": "base64", "media_type": mime, "data": data}
            }));
        }
    }
    content.push(json!({"type": "text", "text": text}));
    Value::Array(content)
}

/// Thinking budgets are bounded by the request's output ceiling and only sent
/// to model families whose Messages endpoint accepts extended thinking.
fn thinking_budget(model: &str, max_tokens: u32, effort: Option<&str>) -> Option<u32> {
    let effort = effort?;
    let lower = model.to_ascii_lowercase();
    if lower.contains("claude-2") || lower.contains("claude-3-") {
        return None;
    }
    if !["opus", "sonnet", "fable", "haiku"]
        .iter()
        .any(|part| lower.contains(part))
    {
        return None;
    }
    if max_tokens < 2048 {
        return None;
    }
    let share = match effort {
        "low" => max_tokens / 4,
        "medium" => max_tokens / 3,
        "high" | "xhigh" | "max" => max_tokens / 2,
        _ => return None,
    };
    let budget = share.min(if effort == "low" { 2048 } else { 16_384 });
    Some(budget.clamp(1024, max_tokens - 1))
}

fn cacheable(mut block: Value) -> Value {
    if let Some(object) = block.as_object_mut() {
        object.insert("cache_control".into(), json!({"type": "ephemeral"}));
    }
    block
}

/// Rebuild one assistant wire turn from native Anthropic content blocks while
/// honoring explicit host edits to text or tool arguments. Invalid or unsigned
/// thinking blocks are dropped on the wire, never in stored history.
fn assistant_content(reply: &Reply<Value>) -> Vec<Value> {
    let mut content = Vec::new();
    let mut replayed = std::collections::HashSet::new();
    let mut text_pushed = false;
    if let Some(blocks) = reply
        .state
        .as_object()
        .and_then(|object| object.get("content"))
        .and_then(Value::as_array)
    {
        for block in blocks {
            match block["type"].as_str() {
                Some("thinking") => {
                    let signature = block["signature"].as_str().unwrap_or_default();
                    let thinking = block["thinking"].as_str().unwrap_or_default();
                    if !signature.is_empty() && !thinking.is_empty() {
                        content.push(json!({
                            "type": "thinking",
                            "thinking": thinking,
                            "signature": signature,
                        }));
                    }
                }
                Some("redacted_thinking") => {
                    if let Some(data) = block["data"].as_str().filter(|data| !data.is_empty()) {
                        content.push(json!({"type": "redacted_thinking", "data": data}));
                    }
                }
                Some("text") => {
                    if !reply.text.is_empty() && !text_pushed {
                        content.push(json!({"type": "text", "text": reply.text}));
                        text_pushed = true;
                    }
                }
                Some("tool_use") => {
                    let Some(id) = block["id"].as_str() else {
                        continue;
                    };
                    if let Some(call) = reply.calls.iter().find(|call| call.id == id)
                        && replayed.insert(call.id.clone())
                    {
                        content.push(json!({
                            "type": "tool_use",
                            "id": call.id,
                            "name": call.name,
                            "input": call.arguments,
                        }));
                    }
                }
                _ => {}
            }
        }
    }
    if !reply.text.is_empty() && !text_pushed {
        let at = content
            .iter()
            .position(|block| block["type"] == "tool_use")
            .unwrap_or(content.len());
        content.insert(at, json!({"type": "text", "text": reply.text}));
    }
    for call in &reply.calls {
        if replayed.insert(call.id.clone()) {
            content.push(json!({
                "type": "tool_use",
                "id": call.id,
                "name": call.name,
                "input": call.arguments,
            }));
        }
    }
    if content.is_empty() {
        content.push(json!({"type": "text", "text": " "}));
    }
    content
}

pub(super) fn encode(
    model: &str,
    instructions: &str,
    req: &Request<'_, Value>,
    options: Options<'_>,
) -> Value {
    let mut messages: Vec<Value> = vec![json!({
        "role": "user",
        "content": user_content(req.prompt, req.images)
    })];
    let mut pending_tool_results: Vec<Value> = Vec::new();
    let flush_tools = |messages: &mut Vec<Value>, results: &mut Vec<Value>| {
        if results.is_empty() {
            return;
        }
        messages.push(json!({"role": "user", "content": std::mem::take(results)}));
    };
    for exchange in req.history {
        let reply = &exchange.reply;
        let user_state = reply.state.as_object().filter(|_| {
            reply.calls.is_empty()
                && exchange.observations.is_empty()
                && matches!(
                    reply.state.get("role").and_then(Value::as_str),
                    Some("user" | "developer")
                )
                && reply.state.get("content").and_then(Value::as_str).is_some()
        });
        if let Some(state) = user_state {
            flush_tools(&mut messages, &mut pending_tool_results);
            let content = state
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let images: Vec<String> = state
                .get("images")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            messages.push(json!({"role": "user", "content": user_content(content, &images)}));
            continue;
        }
        flush_tools(&mut messages, &mut pending_tool_results);
        messages.push(json!({
            "role": "assistant",
            "content": assistant_content(reply)
        }));
        for obs in &exchange.observations {
            pending_tool_results.push(json!({
                "type": "tool_result",
                "tool_use_id": obs.id,
                "content": obs.output
            }));
        }
    }
    flush_tools(&mut messages, &mut pending_tool_results);
    let mut body = json!({
        "model": model,
        "max_tokens": options.max_tokens.max(1),
        "stream": true,
        "messages": messages
    });
    if !instructions.is_empty() {
        body["system"] = if options.cache {
            json!([cacheable(json!({"type": "text", "text": instructions}))])
        } else {
            json!(instructions)
        };
    }
    if let Some(budget) = thinking_budget(model, options.max_tokens, options.effort) {
        body["thinking"] = json!({"type": "enabled", "budget_tokens": budget});
    }
    if let Some(action) = req.action {
        let mut tool = json!({
            "name": action.name,
            "description": action.description,
            "input_schema": action.parameters
        });
        if options.cache {
            tool = cacheable(tool);
        }
        body["tools"] = json!([tool]);
    }
    body
}

enum Block {
    Text {
        text: String,
    },
    Thinking {
        thinking: String,
        signature: String,
    },
    Redacted {
        data: String,
    },
    Tool {
        id: String,
        name: String,
        arguments: String,
    },
}

fn tool_arguments(raw: &str) -> Result<Value, Error> {
    let arguments: Value = if raw.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(raw).map_err(|_| Error::InvalidResponse)?
    };
    if !arguments.is_object() {
        return Err(Error::InvalidResponse);
    }
    Ok(arguments)
}

#[derive(Default)]
pub(super) struct Stream {
    blocks: BTreeMap<u64, Block>,
    usage: Usage,
    reported: Option<Usage>,
    finished: bool,
    stop_reason: Option<String>,
}

impl Stream {
    pub(super) fn reported_usage(&self) -> Option<Usage> {
        self.reported
    }

    pub(super) fn push_with(
        &mut self,
        data: &Value,
        on_delta: &mut dyn FnMut(Delta),
    ) -> Result<Option<Reply<Value>>, Error> {
        match data["type"].as_str() {
            Some("message_start") => {
                let usage = &data["message"]["usage"];
                self.usage.input = usage["input_tokens"].as_u64();
                self.usage.cached = usage["cache_read_input_tokens"].as_u64();
                self.usage.output = usage["output_tokens"].as_u64();
                Ok(None)
            }
            Some("content_block_start") => {
                let index = data["index"].as_u64().ok_or(Error::InvalidResponse)?;
                let block = &data["content_block"];
                let entry = match block["type"].as_str() {
                    Some("text") => {
                        let text = block["text"].as_str().unwrap_or_default().to_owned();
                        if !text.is_empty() {
                            on_delta(Delta::Text(text.clone()));
                        }
                        Block::Text { text }
                    }
                    Some("thinking") => {
                        let thinking = block["thinking"].as_str().unwrap_or_default().to_owned();
                        if !thinking.is_empty() {
                            on_delta(Delta::Reasoning(thinking.clone()));
                        }
                        Block::Thinking {
                            thinking,
                            signature: block["signature"].as_str().unwrap_or_default().to_owned(),
                        }
                    }
                    Some("redacted_thinking") => Block::Redacted {
                        data: block["data"].as_str().unwrap_or_default().to_owned(),
                    },
                    Some("tool_use") => {
                        let id = block["id"].as_str().unwrap_or("").to_owned();
                        let name = block["name"].as_str().unwrap_or("").to_owned();
                        if id.trim().is_empty() || name.trim().is_empty() {
                            return Err(Error::InvalidResponse);
                        }
                        let initial = if block["input"].is_object()
                            && block["input"].as_object().is_some_and(|o| !o.is_empty())
                        {
                            block["input"].to_string()
                        } else {
                            String::new()
                        };
                        Block::Tool {
                            id,
                            name,
                            arguments: initial,
                        }
                    }
                    _ => return Ok(None),
                };
                if self.blocks.insert(index, entry).is_some() {
                    return Err(Error::InvalidResponse);
                }
                Ok(None)
            }
            Some("content_block_delta") => {
                let index = data["index"].as_u64().ok_or(Error::InvalidResponse)?;
                let delta = &data["delta"];
                let Some(block) = self.blocks.get_mut(&index) else {
                    return Err(Error::InvalidResponse);
                };
                match delta["type"].as_str() {
                    Some("text_delta") => {
                        if let Some(text) = delta["text"].as_str()
                            && let Block::Text { text: current } = block
                        {
                            current.push_str(text);
                            if !text.is_empty() {
                                on_delta(Delta::Text(text.to_owned()));
                            }
                        }
                    }
                    Some("thinking_delta") => {
                        if let Some(text) = delta["thinking"].as_str()
                            && let Block::Thinking { thinking, .. } = block
                        {
                            thinking.push_str(text);
                            if !text.is_empty() {
                                on_delta(Delta::Reasoning(text.to_owned()));
                            }
                        }
                    }
                    Some("signature_delta") => {
                        if let Some(signature) = delta["signature"].as_str()
                            && let Block::Thinking {
                                signature: current, ..
                            } = block
                        {
                            current.push_str(signature);
                        }
                    }
                    Some("input_json_delta") => {
                        let arguments = block_arguments(block)?;
                        if let Some(part) = delta["partial_json"].as_str() {
                            arguments.push_str(part);
                        }
                    }
                    _ => {}
                }
                Ok(None)
            }
            Some("message_delta") => {
                if let Some(output) = data["usage"]["output_tokens"].as_u64() {
                    self.usage.output = Some(output);
                }
                if let Some(cached) = data["usage"]["cache_read_input_tokens"].as_u64() {
                    self.usage.cached = Some(cached);
                }
                self.reported = Some(self.usage);
                if let Some(reason) = data["delta"]["stop_reason"].as_str() {
                    self.stop_reason = Some(reason.to_owned());
                }
                Ok(None)
            }
            Some("message_stop") => {
                self.finished = true;
                self.finish().map(Some)
            }
            Some("error") => match data["error"]["type"].as_str() {
                Some("overloaded_error") => Err(Error::Overloaded(
                    reqwest::StatusCode::from_u16(529).unwrap(),
                )),
                Some("rate_limit_error") => Err(Error::RateLimited {
                    retry_after_ms: None,
                    quota_exhausted: false,
                }),
                _ => Err(Error::InvalidResponse),
            },
            Some("ping" | "content_block_stop") | None => Ok(None),
            Some(_) => Ok(None),
        }
    }

    fn finish(&mut self) -> Result<Reply<Value>, Error> {
        if !self.finished {
            return Err(Error::Incomplete);
        }
        match self.stop_reason.as_deref() {
            Some("max_tokens") => return Err(Error::OutputLimit),
            Some("refusal") => return Err(Error::Refused),
            _ => {}
        }
        let mut text = String::new();
        let mut calls = Vec::new();
        let mut content = Vec::new();
        for (_, block) in std::mem::take(&mut self.blocks) {
            match block {
                Block::Text { text: piece } => {
                    if !piece.is_empty() {
                        content.push(json!({"type": "text", "text": piece}));
                    }
                    text.push_str(&piece);
                }
                Block::Thinking {
                    thinking,
                    signature,
                } => {
                    content.push(json!({
                        "type": "thinking",
                        "thinking": thinking,
                        "signature": signature,
                    }));
                }
                Block::Redacted { data } => {
                    content.push(json!({"type": "redacted_thinking", "data": data}));
                }
                Block::Tool {
                    id,
                    name,
                    arguments,
                } => {
                    let arguments = tool_arguments(&arguments)?;
                    content.push(json!({
                        "type": "tool_use",
                        "id": id,
                        "name": name,
                        "input": arguments,
                    }));
                    calls.push(Call {
                        id,
                        name,
                        arguments,
                    });
                }
            }
        }
        let usage = self.usage;
        Ok(Reply {
            text,
            calls,
            state: json!({"content": content}),
            usage,
        })
    }
}

fn block_arguments(block: &mut Block) -> Result<&mut String, Error> {
    match block {
        Block::Tool { arguments, .. } => Ok(arguments),
        _ => Err(Error::InvalidResponse),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::Decoder;
    use crate::{Client, Provider};
    use jeeves_kernel::{Action, Exchange, Observation};

    fn options(max_tokens: u32, effort: Option<&str>) -> Options<'_> {
        Options {
            max_tokens,
            effort,
            cache: true,
        }
    }

    #[test]
    fn encodes_tool_use_and_results() {
        let action = Action {
            name: "bash".into(),
            description: "run".into(),
            parameters: json!({"type": "object"}),
        };
        let history = vec![
            Exchange {
                reply: Reply {
                    text: "checking".into(),
                    calls: vec![Call {
                        id: "c1".into(),
                        name: "bash".into(),
                        arguments: json!({"command": "ls"}),
                    }],
                    state: json!({"content": [
                        {"type": "thinking", "thinking": "plan", "signature": "sig"},
                        {"type": "text", "text": "checking"},
                        {"type": "tool_use", "id": "c1", "name": "bash", "input": {"command": "ls"}}
                    ]}),
                    usage: Usage::default(),
                },
                observations: vec![Observation {
                    id: "c1".into(),
                    output: "file".into(),
                }],
            },
            Exchange {
                reply: Reply {
                    text: String::new(),
                    calls: vec![],
                    state: json!({"role": "user", "content": "next"}),
                    usage: Usage::default(),
                },
                observations: vec![],
            },
        ];
        let req = Request {
            prompt: "hello",
            history: &history,
            action: Some(&action),
            images: &[],
        };
        let body = encode(
            "claude-sonnet-4",
            "system instructions",
            &req,
            options(32_000, Some("high")),
        );
        assert_eq!(body["model"], "claude-sonnet-4");
        assert_eq!(body["max_tokens"], 32_000);
        assert_eq!(body["thinking"]["type"], "enabled");
        assert!(body["thinking"]["budget_tokens"].as_u64().unwrap() >= 1024);
        assert_eq!(body["system"][0]["text"], "system instructions");
        assert_eq!(body["system"][0]["cache_control"]["type"], "ephemeral");
        assert_eq!(body["tools"][0]["name"], "bash");
        assert_eq!(body["tools"][0]["cache_control"]["type"], "ephemeral");
        let content = body["messages"][1]["content"].as_array().unwrap();
        assert_eq!(content[0]["type"], "thinking");
        assert_eq!(content[0]["signature"], "sig");
        assert_eq!(content[1]["type"], "text");
        assert_eq!(content[2]["type"], "tool_use");
        assert_eq!(body["messages"][2]["content"][0]["type"], "tool_result");
        assert_eq!(body["messages"][3]["content"], "next");
    }

    #[test]
    fn drops_unsigned_thinking_and_replays_edited_arguments() {
        let mut reply = Reply {
            text: "edited".into(),
            calls: vec![Call {
                id: "c1".into(),
                name: "bash".into(),
                arguments: json!({"command": "pwd"}),
            }],
            state: json!({"content": [
                {"type": "thinking", "thinking": "unsigned", "signature": ""},
                {"type": "thinking", "thinking": "signed", "signature": "sig"},
                {"type": "text", "text": "old"},
                {"type": "tool_use", "id": "c1", "name": "bash", "input": {"command": "ls"}}
            ]}),
            usage: Usage::default(),
        };
        assert!(crate::set_call_argument(
            &mut reply,
            0,
            "command",
            json!("pwd")
        ));
        let history = vec![Exchange {
            reply,
            observations: vec![Observation {
                id: "c1".into(),
                output: "x".into(),
            }],
        }];
        let req = Request {
            prompt: "go",
            history: &history,
            action: None,
            images: &[],
        };
        let body = encode(
            "claude-sonnet-4",
            "s",
            &req,
            Options {
                max_tokens: 4096,
                effort: None,
                cache: false,
            },
        );
        let content = body["messages"][1]["content"].as_array().unwrap();
        assert_eq!(content.len(), 3);
        assert_eq!(content[0]["thinking"], "signed");
        assert_eq!(content[1]["text"], "edited");
        assert_eq!(content[2]["input"]["command"], "pwd");
    }

    #[test]
    fn encodes_prompt_images_as_base64_blocks() {
        let images = vec!["data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=".to_owned()];
        let req = Request {
            prompt: "look",
            history: &[],
            action: None,
            images: &images,
        };
        let body = encode("claude-test", "system", &req, options(8192, None));
        let content = body["messages"][0]["content"]
            .as_array()
            .expect("content array");
        assert_eq!(content[0]["type"], "image");
        assert_eq!(content[0]["source"]["type"], "base64");
        assert_eq!(content[0]["source"]["media_type"], "image/png");
        assert_eq!(content[1]["type"], "text");
        assert_eq!(content[1]["text"], "look");
    }

    #[test]
    fn streams_text_thinking_signature_and_tool_calls() {
        let deltas = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = deltas.clone();
        let observer = std::sync::Arc::new(std::sync::Mutex::new(Box::new(move |delta| {
            sink.lock().unwrap().push(delta);
        })
            as Box<dyn FnMut(Delta) + Send>));
        let mut decoder = Decoder::with_observer(Provider::Anthropic, Some(observer));
        let packet = concat!(
            "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":12,\"cache_read_input_tokens\":3,\"output_tokens\":1}}}\n\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"think\"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"sig-1\"}}\n\n",
            "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hel\"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"lo\"}}\n\n",
            "data: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"tool_use\",\"id\":\"tool_1\",\"name\":\"bash\"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"command\\\":\\\"ls\\\"}\"}}\n\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":5}}\n\n",
            "data: {\"type\":\"message_stop\"}\n\n"
        );
        let reply = decoder.push(packet.as_bytes()).unwrap().unwrap();
        assert_eq!(reply.text, "Hello");
        assert_eq!(reply.calls.len(), 1);
        assert_eq!(reply.calls[0].arguments["command"], "ls");
        assert_eq!(reply.usage.input, Some(12));
        assert_eq!(reply.usage.cached, Some(3));
        assert_eq!(reply.usage.output, Some(5));
        assert_eq!(reply.state["content"][0]["type"], "thinking");
        assert_eq!(reply.state["content"][0]["signature"], "sig-1");
        assert_eq!(
            deltas.lock().unwrap().clone(),
            vec![
                Delta::Reasoning("think".into()),
                Delta::Text("Hel".into()),
                Delta::Text("lo".into())
            ]
        );
    }

    #[test]
    fn output_limit_is_not_reported_as_transport_incomplete() {
        let mut decoder = Decoder::new(Provider::Anthropic);
        let packet = concat!(
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"tool_1\",\"name\":\"bash\"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"command\\\":\\\"ec\"}}\n\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"max_tokens\"},\"usage\":{\"output_tokens\":9}}\n\n",
            "data: {\"type\":\"message_stop\"}\n\n"
        );
        assert!(matches!(
            decoder.push(packet.as_bytes()),
            Err(Error::OutputLimit)
        ));
        assert_eq!(decoder.reported.and_then(|u| u.output), Some(9));
    }

    #[test]
    fn http_classification_handles_anthropic_and_quota_errors() {
        let client = Client::new_for(Provider::Anthropic, "claude-sonnet-4", "fixture").unwrap();
        assert!(
            client
                .prepare(&Request {
                    prompt: "hi",
                    history: &[],
                    action: None,
                    images: &[],
                })
                .is_ok()
        );
        let long = json!({"type":"error","error":{"type":"invalid_request_error","message":"prompt is too long: 210000 tokens > 200000 maximum"}});
        assert_eq!(
            super::super::classify_http_error(
                Provider::Anthropic,
                reqwest::StatusCode::BAD_REQUEST,
                long,
                None
            ),
            Error::ContextLimit
        );
        let quota =
            json!({"error":{"code":"insufficient_quota","message":"credit_balance_exhausted"}});
        assert_eq!(
            super::super::classify_http_error(
                Provider::Anthropic,
                reqwest::StatusCode::TOO_MANY_REQUESTS,
                quota,
                Some(1000)
            ),
            Error::RateLimited {
                retry_after_ms: Some(1000),
                quota_exhausted: true
            }
        );
        let limited = json!({"error":{"type":"rate_limit_error"}});
        assert_eq!(
            super::super::classify_http_error(
                Provider::Anthropic,
                reqwest::StatusCode::TOO_MANY_REQUESTS,
                limited,
                Some(1000)
            ),
            Error::RateLimited {
                retry_after_ms: Some(1000),
                quota_exhausted: false
            }
        );
    }
}
