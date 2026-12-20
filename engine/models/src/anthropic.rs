//! Anthropic Messages API encoding and streaming decoder for the shared kernel.
use super::{Call, Delta, Error, Reply, Request, Usage, image_data};
use serde_json::{Value, json};
use std::collections::BTreeMap;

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

pub(super) fn encode(model: &str, instructions: &str, req: &Request<'_, Value>) -> Value {
    let mut messages: Vec<Value> =
        vec![json!({"role": "user", "content": user_content(req.prompt, req.images)})];
    let mut pending_tool_results: Vec<Value> = Vec::new();
    let flush_tools = |messages: &mut Vec<Value>, results: &mut Vec<Value>| {
        if results.is_empty() {
            return;
        }
        messages.push(json!({"role": "user", "content": std::mem::take(results)}));
    };
    for exchange in req.history {
        let reply = &exchange.reply;
        if reply.calls.is_empty()
            && exchange.observations.is_empty()
            && matches!(reply.state["role"].as_str(), Some("user" | "developer"))
            && let Some(content) = reply.state["content"].as_str()
        {
            flush_tools(&mut messages, &mut pending_tool_results);
            let images: Vec<String> = reply.state["images"]
                .as_array()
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
        let mut content = Vec::new();
        if !reply.text.is_empty() {
            content.push(json!({"type": "text", "text": reply.text}));
        }
        for call in &reply.calls {
            content.push(json!({
                "type": "tool_use",
                "id": call.id,
                "name": call.name,
                "input": call.arguments
            }));
        }
        if content.is_empty() {
            content.push(json!({"type": "text", "text": " "}));
        }
        messages.push(json!({"role": "assistant", "content": content}));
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
        "max_tokens": 8192,
        "stream": true,
        "messages": messages
    });
    if !instructions.is_empty() {
        body["system"] = json!(instructions);
    }
    if let Some(action) = req.action {
        body["tools"] = json!([{
            "name": action.name,
            "description": action.description,
            "input_schema": action.parameters
        }]);
    }
    body
}

#[derive(Default)]
struct PartialCall {
    id: String,
    name: String,
    arguments: String,
}

#[derive(Default)]
pub(super) struct Stream {
    text: String,
    calls: BTreeMap<u64, PartialCall>,
    usage: Usage,
    finished: bool,
    stop_reason: Option<String>,
}

impl Stream {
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
                if block["type"].as_str() == Some("tool_use") {
                    let id = block["id"].as_str().unwrap_or("").to_owned();
                    let name = block["name"].as_str().unwrap_or("").to_owned();
                    if id.trim().is_empty() || name.trim().is_empty() {
                        return Err(Error::InvalidResponse);
                    }
                    self.calls.insert(
                        index,
                        PartialCall {
                            id,
                            name,
                            arguments: String::new(),
                        },
                    );
                }
                Ok(None)
            }
            Some("content_block_delta") => {
                let index = data["index"].as_u64().ok_or(Error::InvalidResponse)?;
                let delta = &data["delta"];
                match delta["type"].as_str() {
                    Some("text_delta") => {
                        if let Some(text) = delta["text"].as_str() {
                            self.text.push_str(text);
                            if !text.is_empty() {
                                on_delta(Delta::Text(text.to_owned()));
                            }
                        }
                    }
                    Some("thinking_delta") => {
                        if let Some(text) = delta["thinking"].as_str()
                            && !text.is_empty()
                        {
                            on_delta(Delta::Reasoning(text.to_owned()));
                        }
                    }
                    Some("input_json_delta") => {
                        let call = self.calls.get_mut(&index).ok_or(Error::InvalidResponse)?;
                        if let Some(part) = delta["partial_json"].as_str() {
                            call.arguments.push_str(part);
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
                if let Some(reason) = data["delta"]["stop_reason"].as_str() {
                    self.stop_reason = Some(reason.to_owned());
                }
                Ok(None)
            }
            Some("message_stop") => {
                self.finished = true;
                self.finish().map(Some)
            }
            Some("error") => Err(Error::InvalidResponse),
            Some("ping" | "content_block_stop") | None => Ok(None),
            Some(_) => Ok(None),
        }
    }

    fn finish(&mut self) -> Result<Reply<Value>, Error> {
        if !self.finished {
            return Err(Error::Incomplete);
        }
        if matches!(self.stop_reason.as_deref(), Some("max_tokens")) {
            return Err(Error::Incomplete);
        }
        let mut calls = Vec::new();
        for (_, partial) in std::mem::take(&mut self.calls) {
            let arguments: Value = if partial.arguments.trim().is_empty() {
                json!({})
            } else {
                serde_json::from_str(&partial.arguments).map_err(|_| Error::InvalidResponse)?
            };
            if !arguments.is_object() {
                return Err(Error::InvalidResponse);
            }
            calls.push(Call {
                id: partial.id,
                name: partial.name,
                arguments,
            });
        }
        let text = std::mem::take(&mut self.text);
        Ok(Reply {
            text,
            calls,
            state: Value::Array(vec![]),
            usage: self.usage,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Provider;
    use crate::stream::Decoder;

    #[test]
    fn encodes_tool_use_and_results() {
        let action = jeeves_kernel::Action {
            name: "bash".into(),
            description: "run".into(),
            parameters: json!({"type": "object"}),
        };
        let history = vec![
            jeeves_kernel::Exchange {
                reply: Reply {
                    text: "checking".into(),
                    calls: vec![Call {
                        id: "c1".into(),
                        name: "bash".into(),
                        arguments: json!({"command": "ls"}),
                    }],
                    state: Value::Array(vec![]),
                    usage: Usage::default(),
                },
                observations: vec![jeeves_kernel::Observation {
                    id: "c1".into(),
                    output: "file".into(),
                }],
            },
            jeeves_kernel::Exchange {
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
        let body = encode("claude-test", "system instructions", &req);
        assert_eq!(body["model"], "claude-test");
        assert_eq!(body["system"], "system instructions");
        assert_eq!(body["tools"][0]["name"], "bash");
        assert_eq!(body["messages"][1]["content"][0]["type"], "text");
        assert_eq!(body["messages"][1]["content"][1]["type"], "tool_use");
        assert_eq!(body["messages"][2]["content"][0]["type"], "tool_result");
        assert_eq!(body["messages"][3]["content"], "next");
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
        let body = encode("claude-test", "system", &req);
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
    fn streams_text_and_tool_calls() {
        let deltas = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = deltas.clone();
        let observer = std::sync::Arc::new(std::sync::Mutex::new(Box::new(move |delta| {
            sink.lock().unwrap().push(delta);
        })
            as Box<dyn FnMut(Delta) + Send>));
        let mut decoder = Decoder::with_observer(Provider::Anthropic, Some(observer));
        let packet = concat!(
            "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":12,\"output_tokens\":1}}}\n\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hel\"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"lo\"}}\n\n",
            "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"tool_1\",\"name\":\"bash\"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"command\\\":\\\"ls\\\"}\"}}\n\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":5}}\n\n",
            "data: {\"type\":\"message_stop\"}\n\n"
        );
        let reply = decoder.push(packet.as_bytes()).unwrap().unwrap();
        assert_eq!(reply.text, "Hello");
        assert_eq!(reply.calls.len(), 1);
        assert_eq!(reply.calls[0].arguments["command"], "ls");
        assert_eq!(reply.usage.input, Some(12));
        assert_eq!(reply.usage.output, Some(5));
        assert_eq!(
            deltas.lock().unwrap().clone(),
            vec![Delta::Text("Hel".into()), Delta::Text("lo".into())]
        );
    }
}
