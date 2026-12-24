//! OpenAI-compatible Chat Completions encoding and streaming decoder.
//! DeepSeek shares the wire format and adds reasoning content/thinking options.
use super::{Call, Error, Reply, Request, Usage, image_data};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn content_value(text: &str, images: &[String]) -> Value {
    let valid: Vec<&String> = images
        .iter()
        .filter(|image| image_data(image).is_some())
        .collect();
    if valid.is_empty() {
        return Value::String(text.to_owned());
    }
    let mut parts = vec![json!({"type": "text", "text": text})];
    for image in valid {
        parts.push(json!({"type": "image_url", "image_url": {"url": image}}));
    }
    Value::Array(parts)
}

fn state_images(state: &Value) -> Vec<String> {
    state["images"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Encode a kernel request as Chat Completions. `reasoning_effort` is set
/// only for DeepSeek, whose assistant turns carry `reasoning_content` and
/// which requires the thinking toggle; generic compatible gateways use None.
pub(super) fn encode(
    model: &str,
    reasoning_effort: Option<&str>,
    req: &Request<'_, Value>,
) -> Value {
    // "none" disables DeepSeek thinking; `thinking: enabled` with an effort
    // of "none" still spends reasoning tokens on the DeepSeek endpoint.
    let thinking = reasoning_effort.filter(|effort| *effort != "none");
    let mut messages = vec![json!({
        "role": "user",
        "content": content_value(req.prompt, req.images)
    })];
    for exchange in req.history {
        let reply = &exchange.reply;
        if reply.calls.is_empty()
            && exchange.observations.is_empty()
            && matches!(reply.state["role"].as_str(), Some("user" | "developer"))
            && let Some(content) = reply.state["content"].as_str()
        {
            messages.push(json!({
                "role": "user",
                "content": content_value(content, &state_images(&reply.state))
            }));
            continue;
        }
        let mut assistant = json!({"role": "assistant", "content": reply.text});
        // DeepSeek requires every retained assistant state when tools are
        // present, including answers without tool calls. Keep the prefix stable.
        // https://api-docs.deepseek.com/guides/thinking_mode#tool-calls
        if thinking.is_some() && req.action.is_some() {
            assistant["reasoning_content"] = reply.state["reasoning_content"]
                .as_str()
                .unwrap_or_default()
                .into();
        }
        if !reply.calls.is_empty() {
            let calls = reply
                .calls
                .iter()
                .map(|call| {
                    let args = reply.state["arguments"][&call.id]
                        .as_str()
                        .map_or_else(|| call.arguments.to_string(), str::to_owned);
                    json!({
                        "id": call.id,
                        "type": "function",
                        "function": {"name": call.name, "arguments": args}
                    })
                })
                .collect();
            assistant["tool_calls"] = Value::Array(calls);
        }
        messages.push(assistant);
        for obs in &exchange.observations {
            messages.push(json!({
                "role": "tool",
                "tool_call_id": obs.id,
                "content": obs.output
            }));
        }
    }
    let mut body = json!({
        "model": model,
        "messages": messages,
        "stream": true,
        "stream_options": {"include_usage": true}
    });
    match reasoning_effort {
        Some("none") => body["thinking"] = json!({"type": "disabled"}),
        Some(effort) => {
            body["thinking"] = json!({"type": "enabled"});
            body["reasoning_effort"] = json!(effort);
        }
        None => {}
    }
    if let Some(action) = req.action {
        body["tools"] = json!([{
            "type": "function",
            "function": {
                "name": action.name,
                "description": action.description,
                "parameters": action.parameters
            }
        }]);
    }
    body
}

/// Place the current instructions after the latest input and before any
/// assistant/tool messages from that turn. Do not split a tool exchange.
pub(super) fn insert_turn_system_message(
    messages: &mut Vec<Value>,
    instructions: &str,
) -> Result<(), Error> {
    let user = messages
        .iter()
        .rposition(|message| message["role"] == "user")
        .ok_or(Error::Configuration)?;
    messages.insert(user + 1, json!({"role": "system", "content": instructions}));
    Ok(())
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
    reasoning: String,
    calls: BTreeMap<u64, PartialCall>,
    pub(super) usage: Option<Usage>,
    finished: bool,
}

fn append(field: &Value, dest: &mut String) -> Result<(), Error> {
    if !field.is_null() {
        dest.push_str(field.as_str().ok_or(Error::InvalidResponse)?);
    }
    Ok(())
}

impl Stream {
    pub(super) fn push(&mut self, chunk: &Value) -> Result<(), Error> {
        let usage = &chunk["usage"];
        if !usage.is_null() {
            if !usage.is_object() || self.usage.is_some() {
                return Err(Error::InvalidResponse);
            }
            self.usage = Some(Usage {
                input: usage["prompt_tokens"].as_u64(),
                output: usage["completion_tokens"].as_u64(),
                cached: usage["prompt_cache_hit_tokens"]
                    .as_u64()
                    .or_else(|| usage["prompt_tokens_details"]["cached_tokens"].as_u64()),
                reasoning: usage["completion_tokens_details"]["reasoning_tokens"].as_u64(),
            });
        }
        let choices = chunk["choices"].as_array().ok_or(Error::InvalidResponse)?;
        if choices.is_empty() && usage.is_object() && self.finished {
            return Ok(());
        }
        let [choice] = choices.as_slice() else {
            return Err(Error::InvalidResponse);
        };
        if self.finished || choice.get("index").is_some_and(|i| i.as_u64() != Some(0)) {
            return Err(Error::InvalidResponse);
        }
        let delta = &choice["delta"];
        if !delta["refusal"].is_null() || choice["finish_reason"] == "content_filter" {
            return Err(Error::Refused);
        }
        if !delta.is_object() || (!delta["role"].is_null() && delta["role"] != "assistant") {
            return Err(Error::InvalidResponse);
        }
        append(&delta["content"], &mut self.text)?;
        append(&delta["reasoning_content"], &mut self.reasoning)?;
        if !delta["tool_calls"].is_null() {
            for item in delta["tool_calls"]
                .as_array()
                .ok_or(Error::InvalidResponse)?
            {
                let index = item["index"].as_u64().ok_or(Error::InvalidResponse)?;
                let call = self.calls.entry(index).or_default();
                let function = &item["function"];
                if !function.is_object()
                    || (!item["type"].is_null() && item["type"] != "function")
                    || (!item["id"].is_null() && !call.id.is_empty())
                {
                    return Err(Error::InvalidResponse);
                }
                append(&item["id"], &mut call.id)?;
                append(&function["name"], &mut call.name)?;
                append(&function["arguments"], &mut call.arguments)?;
            }
        }
        match &choice["finish_reason"] {
            Value::Null => return Ok(()),
            reason if reason == "stop" && self.calls.is_empty() => (),
            reason if reason == "tool_calls" && !self.calls.is_empty() => (),
            reason if reason == "length" || reason == "insufficient_system_resource" => {
                return Err(Error::OutputLimit);
            }
            _ => return Err(Error::InvalidResponse),
        }
        self.finished = true;
        Ok(())
    }

    pub(super) fn finish(self) -> Result<Reply<Value>, Error> {
        if !self.finished {
            return Err(Error::Incomplete);
        }
        let mut calls = Vec::with_capacity(self.calls.len());
        let mut state = Value::Null;
        for (index, part) in self.calls {
            if index != calls.len() as u64
                || part.id.trim().is_empty()
                || part.name.trim().is_empty()
                || !state["arguments"][&part.id].is_null()
            {
                return Err(Error::InvalidResponse);
            }
            let arguments: Value =
                serde_json::from_str(&part.arguments).map_err(|_| Error::InvalidResponse)?;
            if !arguments.is_object() {
                return Err(Error::InvalidResponse);
            }
            state["arguments"][&part.id] = Value::String(part.arguments);
            calls.push(Call {
                id: part.id,
                name: part.name,
                arguments,
            });
        }
        state["reasoning_content"] = Value::String(self.reasoning);
        Ok(Reply {
            text: self.text,
            calls,
            state,
            usage: self.usage.unwrap_or_default(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Client, Provider};
    use jeeves_kernel::{Action, Call, Exchange, Observation, Reply, Request, Usage};

    #[test]
    fn encodes_kernel_history_and_tools() {
        let reply = Reply {
            text: "working".into(),
            calls: vec![Call {
                id: "c1".into(),
                name: "bash".into(),
                arguments: json!({"command": "echo hi"}),
            }],
            state: json!({"arguments": {"c1": "{\"command\":\"echo hi\"}"}}),
            usage: Usage::default(),
        };
        let history = vec![
            Exchange {
                reply,
                observations: vec![Observation {
                    id: "c1".into(),
                    output: "exit 0\nhi\n".into(),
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
        let action = Action {
            name: "bash".into(),
            description: "run".into(),
            parameters: json!({"type": "object"}),
        };
        let req = Request {
            prompt: "hello",
            history: &history,
            action: Some(&action),
            images: &[],
        };
        let body = encode("model", None, &req);
        assert_eq!(body["model"], "model");
        assert!(body.get("thinking").is_none());
        assert_eq!(body["messages"][0]["role"], "user");
        assert_eq!(body["messages"][1]["tool_calls"][0]["id"], "c1");
        assert_eq!(body["messages"][2]["tool_call_id"], "c1");
        assert_eq!(body["messages"][3]["content"], "next");
        assert_eq!(body["tools"][0]["function"]["name"], "bash");
    }

    #[test]
    fn encodes_images_as_chat_image_url_parts() {
        let images = vec!["data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=".to_owned()];
        let action = Action {
            name: "bash".into(),
            description: "run".into(),
            parameters: json!({"type": "object"}),
        };
        let req = Request {
            prompt: "look",
            history: &[],
            action: Some(&action),
            images: &images,
        };
        let body = encode("model", None, &req);
        let content = body["messages"][0]["content"]
            .as_array()
            .expect("content array");
        assert_eq!(content[0]["type"], "text");
        assert_eq!(content[1]["type"], "image_url");
        assert_eq!(content[1]["image_url"]["url"], images[0]);
    }

    #[test]
    fn deepseek_adds_thinking_and_reasoning_content() {
        let reply = Reply {
            text: "working".into(),
            calls: vec![Call {
                id: "c1".into(),
                name: "bash".into(),
                arguments: json!({"command": "ls"}),
            }],
            state: json!({
                "arguments": {"c1": "{\"command\":\"ls\"}"},
                "reasoning_content": "thought"
            }),
            usage: Usage::default(),
        };
        let history = vec![Exchange {
            reply,
            observations: vec![Observation {
                id: "c1".into(),
                output: "ok".into(),
            }],
        }];
        let action = Action {
            name: "bash".into(),
            description: "run".into(),
            parameters: json!({"type": "object"}),
        };
        let req = Request {
            prompt: "hello",
            history: &history,
            action: Some(&action),
            images: &[],
        };
        let body = encode("deepseek-flash", Some("high"), &req);
        assert_eq!(body["thinking"], json!({"type": "enabled"}));
        assert_eq!(body["reasoning_effort"], "high");
        assert_eq!(body["messages"][0]["content"], "hello");
        assert_eq!(body["messages"][1]["reasoning_content"], "thought");
    }

    #[test]
    fn deepseek_keeps_images_and_disables_thinking_for_none() {
        let images = vec!["data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=".to_owned()];
        let action = Action {
            name: "bash".into(),
            description: "run".into(),
            parameters: json!({"type": "object"}),
        };
        let req = Request {
            prompt: "look",
            history: &[],
            action: Some(&action),
            images: &images,
        };
        let body = encode("deepseek-flash", Some("none"), &req);
        assert_eq!(body["thinking"], json!({"type": "disabled"}));
        assert!(body.get("reasoning_effort").is_none());
        assert_eq!(body["messages"][0]["content"][0]["type"], "text");
        assert_eq!(body["messages"][0]["content"][1]["type"], "image_url");
        assert_eq!(
            body["messages"][0]["content"][1]["image_url"]["url"],
            images[0]
        );
        let low = encode("deepseek-flash", Some("low"), &req);
        assert_eq!(low["thinking"], json!({"type": "enabled"}));
        assert_eq!(low["reasoning_effort"], "low");
    }

    #[test]
    fn deepseek_preserves_each_assistant_state_across_tools_and_followups() {
        let call = |id: &str, thought: &str| Reply {
            text: "working".into(),
            calls: vec![Call {
                id: id.into(),
                name: "bash".into(),
                arguments: json!({"command": "ls"}),
            }],
            state: json!({
                "arguments": {id: "{\"command\":\"ls\"}"},
                "reasoning_content": thought
            }),
            usage: Usage::default(),
        };
        let history = vec![
            Exchange {
                reply: call("c1", "old thought"),
                observations: vec![Observation {
                    id: "c1".into(),
                    output: "first".into(),
                }],
            },
            Exchange {
                reply: call("c2", "latest thought"),
                observations: vec![Observation {
                    id: "c2".into(),
                    output: "second".into(),
                }],
            },
        ];
        let action = Action {
            name: "bash".into(),
            description: "run".into(),
            parameters: json!({"type": "object"}),
        };
        let req = Request {
            prompt: "hello",
            history: &history,
            action: Some(&action),
            images: &[],
        };
        let body = encode("deepseek-flash", Some("medium"), &req);
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(messages[1]["reasoning_content"], "old thought");
        assert_eq!(messages[3]["reasoning_content"], "latest thought");

        // Even an answer without a tool call belongs to the replayed history.
        let mut with_user = history.clone();
        with_user.push(Exchange {
            reply: Reply {
                text: "done".into(),
                calls: vec![],
                state: json!({"reasoning_content": "answer state"}),
                usage: Usage::default(),
            },
            observations: vec![],
        });
        with_user.push(Exchange {
            reply: Reply {
                text: String::new(),
                calls: vec![],
                state: json!({"role": "user", "content": "next"}),
                usage: Usage::default(),
            },
            observations: vec![],
        });
        let req = Request {
            prompt: "hello",
            history: &with_user,
            action: Some(&action),
            images: &[],
        };
        let next = encode("deepseek-flash", Some("medium"), &req);
        let replay = next["messages"].as_array().unwrap();
        assert_eq!(&replay[..messages.len()], messages.as_slice());
        assert_eq!(replay[5]["reasoning_content"], "answer state");
        assert_eq!(replay[6], json!({"role":"user","content":"next"}));

        let mut continued = with_user.clone();
        continued.push(Exchange {
            reply: call("c3", "current thought"),
            observations: vec![Observation {
                id: "c3".into(),
                output: "third".into(),
            }],
        });
        let active = Request {
            prompt: req.prompt,
            history: &continued,
            action: req.action,
            images: req.images,
        };
        let prepare = |workspace: &str| {
            let client = Client::anonymous(Provider::DeepSeek, "deepseek-flash")
                .unwrap()
                .with_instruction_sections(
                    "fixed contract".to_owned(),
                    workspace.to_owned(),
                    "current communication".to_owned(),
                );
            prepared_body(&client, &active)
        };
        let trusted = prepare("previous workspace instructions");
        let revoked = prepare("");
        let before = trusted["messages"].as_array().unwrap();
        let after = revoked["messages"].as_array().unwrap();
        assert_eq!(
            before[0],
            json!({"role":"system","content":"fixed contract"})
        );
        assert_eq!(&before[1..8], replay.as_slice());
        assert_eq!(&before[..8], &after[..8]);
        assert_eq!(
            before[8],
            json!({"role":"system","content":"previous workspace instructions\n\ncurrent communication"})
        );
        assert_eq!(
            after[8],
            json!({"role":"system","content":"current communication"})
        );
        assert_eq!(&before[9..], &after[9..]);
        assert_eq!(after[9]["reasoning_content"], "current thought");
        assert_eq!(after[9]["tool_calls"][0]["id"], after[10]["tool_call_id"]);
        assert_eq!(trusted["tools"], revoked["tools"]);

        // The provider-specific state must not cross into other protocols.
        let generic = encode("other", None, &req);
        let plain = encode(
            "deepseek-flash",
            Some("medium"),
            &Request {
                action: None,
                ..req
            },
        );
        for body in [generic, plain] {
            assert!(
                body["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|m| m.get("reasoning_content").is_none())
            );
        }
    }

    #[test]
    fn deepseek_flash_keeps_a_leading_system_message_on_compatible_gateways() {
        let req = Request {
            prompt: "first user input",
            action: None,
            history: &[],
            images: &[],
        };
        let client = Client::anonymous(Provider::DeepSeek, "deepseek-flash")
            .unwrap()
            .with_instruction_sections(
                "contract".into(),
                "workspace".into(),
                "communication".into(),
            );
        for base in ["https://api.deepseek.com", "https://api.deepseek.com/v1"] {
            let body = prepared_body(&client.clone().with_api_base(base).unwrap(), &req);
            assert_eq!(
                body["messages"],
                json!([
                    {"role":"system","content":"contract"},
                    {"role":"user","content":"first user input"},
                    {"role":"system","content":"workspace\n\ncommunication"}
                ])
            );
        }
        let pro = Client::anonymous(Provider::DeepSeek, "deepseek-v4-pro")
            .unwrap()
            .with_instruction_sections(
                "contract".into(),
                "workspace".into(),
                "communication".into(),
            );
        let gateway = client.with_api_base("http://127.0.0.1:8080").unwrap();
        for client in [gateway, pro] {
            assert_eq!(
                prepared_body(&client, &req)["messages"],
                json!([
                    {"role":"system","content":"contract\n\nworkspace\n\ncommunication"},
                    {"role":"user","content":"first user input"}
                ])
            );
        }
    }

    fn prepared_body(client: &Client, req: &Request<'_, Value>) -> Value {
        let request = client.prepare(req).unwrap();
        serde_json::from_slice(request.body().and_then(reqwest::Body::as_bytes).unwrap()).unwrap()
    }
}
