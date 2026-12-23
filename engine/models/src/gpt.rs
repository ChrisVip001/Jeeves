use super::{Call, Error, Reply, Request, Usage, image_data};
use serde_json::{Value, json};

pub(super) fn instructions_follow_input(model: &str) -> bool {
    model
        .strip_prefix("gpt-6.")
        .and_then(|version| version.split('-').next()?.parse::<u32>().ok())
        .is_some_and(|minor| minor >= 2)
}

// Restrict strict generation to the small closed schemas we can verify locally.
// Do not make optional properties mandatory on custom environments.
fn strict(parameters: &Value) -> bool {
    let (Some(fields), Some(required)) = (
        parameters["properties"].as_object(),
        parameters["required"].as_array(),
    ) else {
        return false;
    };
    parameters["type"] == "object"
        && parameters["additionalProperties"] == false
        && parameters.as_object().is_some_and(|o| o.len() == 4)
        && fields.len() == required.len()
        && fields.iter().all(|(key, field)| {
            required.iter().any(|v| v == key)
                && field["type"] == "string"
                && field.get("enum").is_none_or(|v| {
                    v.as_array().is_some_and(|options| {
                        !options.is_empty() && options.iter().all(Value::is_string)
                    })
                })
                && field.as_object().is_some_and(|o| {
                    o.keys().all(|k| {
                        matches!(k.as_str(), "type" | "minLength" | "description" | "enum")
                    })
                })
        })
}

fn replay(item: &Value) -> Option<Value> {
    let keys: &[&str] = match item["type"].as_str()? {
        "reasoning" => {
            if item["encrypted_content"].as_str().is_none_or(str::is_empty) {
                return None;
            }
            &["type", "summary", "encrypted_content", "content"]
        }
        "message" => &["type", "role", "content"],
        "function_call" => &["type", "call_id", "name", "arguments"],
        _ => return Some(item.clone()),
    };
    let mut out = serde_json::Map::new();
    for key in keys {
        if let Some(value) = item.get(*key)
            && !value.is_null()
        {
            out.insert((*key).into(), value.clone());
        }
    }
    Some(Value::Object(out))
}

fn input_content(text: &str, images: &[String]) -> Value {
    let valid: Vec<&String> = images
        .iter()
        .filter(|image| image_data(image).is_some())
        .collect();
    if valid.is_empty() {
        return Value::String(text.to_owned());
    }
    let mut content = vec![json!({"type": "input_text", "text": text})];
    for image in valid {
        content.push(json!({"type": "input_image", "image_url": image}));
    }
    Value::Array(content)
}

pub(super) fn encode(model: &str, effort: Option<&str>, req: &Request<'_, Value>) -> Value {
    let mut input = vec![json!({"role": "user", "content": input_content(req.prompt, req.images)})];
    for exchange in req.history {
        let reply = &exchange.reply;
        if let Value::Array(items) = &reply.state {
            input.extend(items.iter().filter_map(replay));
        } else if reply.calls.is_empty()
            && exchange.observations.is_empty()
            && matches!(reply.state["role"].as_str(), Some("user" | "developer"))
            && let Some(content) = reply.state["content"].as_str()
        {
            if reply.state["role"] == "developer" {
                input.push(json!({
                    "type":"message",
                    "role":"developer",
                    "content":[{"type":"input_text","text":content}]
                }));
            } else {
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
                if images.is_empty() {
                    input.push(json!({"role":"user", "content":content}));
                } else {
                    input.push(json!({"role":"user", "content": input_content(content, &images)}));
                }
            }
        }
        input.extend(exchange.observations.iter().map(|observation| {
            json!({
                "type": "function_call_output",
                "call_id": observation.id,
                "output": observation.output
            })
        }));
    }
    let mut body = json!({
        "model": model,
        "store": false,
        "include": ["reasoning.encrypted_content"],
        "stream": true
    });
    if let Some(effort) = effort {
        body["reasoning"] = json!({"effort": effort});
    }
    body["input"] = Value::Array(input);
    if let Some(action) = req.action {
        body["tools"] = json!([{
            "type": "function",
            "name": action.name,
            "description": action.description,
            "parameters": action.parameters,
            "strict": strict(&action.parameters)
        }]);
        body["parallel_tool_calls"] = true.into();
    }
    body
}

fn field<'a>(item: &'a Value, key: &str) -> Result<&'a str, Error> {
    item[key].as_str().ok_or(Error::InvalidResponse)
}

pub(super) fn incomplete_error(response: &Value) -> Error {
    match response["incomplete_details"]["reason"].as_str() {
        Some("max_output_tokens" | "max_tokens") => Error::OutputLimit,
        Some("content_filter") => Error::Refused,
        _ => Error::Incomplete,
    }
}

pub(super) fn decode(response: &Value) -> Result<Reply<Value>, Error> {
    if response["status"] == "incomplete" || !response["incomplete_details"].is_null() {
        return Err(incomplete_error(response));
    }
    if response["status"] != "completed" || !response["error"].is_null() {
        return Err(Error::InvalidResponse);
    }
    let output = response["output"]
        .as_array()
        .ok_or(Error::InvalidResponse)?;
    let mut legacy = None;
    let mut answer = None;
    let mut calls = Vec::<Call>::new();
    for item in output {
        if item.get("status").is_some_and(|s| s != "completed") {
            return Err(Error::Incomplete);
        }
        match field(item, "type")? {
            "reasoning" => {}
            "message" if item["role"] == "assistant" => {
                // Keep progress in the native replay items only. Unphased messages
                // are the fallback for models that do not emit a phase.
                let mut text = match &item["phase"] {
                    Value::Null => Some(legacy.get_or_insert_with(String::new)),
                    phase if phase == "final_answer" => {
                        Some(answer.get_or_insert_with(String::new))
                    }
                    phase if phase == "commentary" || phase == "partial_answer" => None,
                    _ => return Err(Error::InvalidResponse),
                };
                for part in item["content"].as_array().ok_or(Error::InvalidResponse)? {
                    match field(part, "type")? {
                        "output_text" => {
                            let piece = field(part, "text")?;
                            if let Some(dest) = &mut text {
                                dest.push_str(piece);
                            }
                        }
                        "refusal" => return Err(Error::Refused),
                        _ => return Err(Error::InvalidResponse),
                    }
                }
            }
            "function_call" => {
                let id = field(item, "call_id")?;
                let name = field(item, "name")?;
                let arguments: Value = serde_json::from_str(field(item, "arguments")?)
                    .map_err(|_| Error::InvalidResponse)?;
                if id.trim().is_empty()
                    || name.trim().is_empty()
                    || calls.iter().any(|call| call.id == id)
                    || !arguments.is_object()
                {
                    return Err(Error::InvalidResponse);
                }
                calls.push(Call {
                    id: id.into(),
                    name: name.into(),
                    arguments,
                });
            }
            _ => return Err(Error::InvalidResponse),
        }
    }
    let text = match answer.or(legacy) {
        Some(text) => text,
        None if !calls.is_empty() => String::new(),
        None => return Err(Error::Incomplete),
    };
    Ok(Reply {
        text,
        calls,
        state: response["output"].clone(),
        usage: reported_usage(&response["usage"]),
    })
}

pub(super) fn reported_usage(usage: &Value) -> Usage {
    Usage {
        input: usage["input_tokens"].as_u64(),
        output: usage["output_tokens"].as_u64(),
        cached: usage["input_tokens_details"]["cached_tokens"].as_u64(),
        reasoning: usage["output_tokens_details"]["reasoning_tokens"].as_u64(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_prompt_images_as_input_image_parts() {
        let images = vec!["data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=".to_owned()];
        let req = Request {
            prompt: "look",
            history: &[],
            action: None,
            images: &images,
        };
        let body = encode("gpt-test", Some("medium"), &req);
        let content = body["input"][0]["content"]
            .as_array()
            .expect("content array");
        assert_eq!(content[0]["type"], "input_text");
        assert_eq!(content[1]["type"], "input_image");
        assert_eq!(content[1]["image_url"], images[0]);
    }
}
