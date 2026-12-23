//! Keep native provider replay data aligned with an explicit context edit.
//! Never reconstruct unrelated calls, signed reasoning or cached content.
use jeeves_kernel::Reply;
use serde_json::{Value, json};

pub fn set_reply_text(reply: &mut Reply<Value>, text: String) {
    reply.text = text;
    if let Some(object) = reply.state.as_object_mut()
        && let Some(content) = object.get_mut("content")
    {
        if let Some(blocks) = content.as_array_mut() {
            let mut replacement = Some(reply.text.as_str());
            for block in blocks.iter_mut().filter(|block| block["type"] == "text") {
                block["text"] = json!(replacement.take().unwrap_or_default());
            }
            if let Some(text) = replacement {
                let at = blocks
                    .iter()
                    .position(|block| block["type"] == "tool_use")
                    .unwrap_or(blocks.len());
                blocks.insert(at, json!({"type": "text", "text": text}));
            }
        }
        return;
    }
    let Some(items) = reply.state.as_array_mut() else {
        return;
    };
    let mut replacement = Some(reply.text.as_str());
    for message in items.iter_mut().filter(|item| item["type"] == "message") {
        match message.get_mut("content") {
            Some(Value::Array(parts)) => {
                for part in parts.iter_mut().filter(|part| {
                    part["type"]
                        .as_str()
                        .is_some_and(|kind| kind.contains("text"))
                }) {
                    part["text"] = json!(replacement.take().unwrap_or_default());
                }
            }
            Some(Value::String(content)) => {
                *content = replacement.take().unwrap_or_default().into();
            }
            _ => {}
        }
    }
    if let Some(text) = replacement {
        items.push(json!({"type":"message", "role":"assistant",
            "content":[{"type":"output_text","text":text}]}));
    }
}

pub fn set_call_argument(reply: &mut Reply<Value>, index: usize, key: &str, value: Value) -> bool {
    let Some(call) = reply.calls.get_mut(index) else {
        return false;
    };
    let Some(arguments) = call.arguments.as_object_mut() else {
        return false;
    };
    arguments.insert(key.into(), value);
    match &mut reply.state {
        Value::Object(map) => {
            if let Some(original) = map.get_mut("arguments").and_then(Value::as_object_mut) {
                original.insert(call.id.clone(), Value::String(call.arguments.to_string()));
            }
            if let Some(blocks) = map.get_mut("content").and_then(Value::as_array_mut) {
                for block in blocks {
                    if block["type"] == "tool_use" && block["id"] == call.id {
                        block["input"] = call.arguments.clone();
                    }
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                if item["type"] == "function_call" && item["call_id"] == call.id {
                    item["arguments"] = Value::String(call.arguments.to_string());
                }
            }
        }
        _ => {}
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use jeeves_kernel::Call;

    #[test]
    fn edits_preserve_reasoning_other_calls_and_unedited_arguments() {
        let mut reply = Reply {
            text: "old".into(),
            usage: Default::default(),
            calls: ["a", "b"]
                .map(|id| Call {
                    id: id.into(),
                    name: "tool".into(),
                    arguments: json!({"x":1,"y":2}),
                })
                .to_vec(),
            state: json!([
                {"type":"reasoning","encrypted_content":"retain"},
                {"type":"function_call","call_id":"a","arguments":"{ \"x\":1, \"y\":2 }"},
                {"type":"message","content":[{"type":"output_text","text":"old"}]},
                {"type":"function_call","call_id":"b","arguments":"{}"},
                {"type":"message","content":"tail"}
            ]),
        };
        let prefix = reply.state.as_array().unwrap()[..2].to_owned();
        set_reply_text(&mut reply, "new".into());
        assert!(set_call_argument(&mut reply, 1, "x", json!(3)));
        assert_eq!(&reply.state.as_array().unwrap()[..2], &prefix);
        assert_eq!(reply.state[2]["content"][0]["text"], "new");
        assert_eq!(reply.state[4]["content"], "");
        assert_eq!(
            reply.state[3]["arguments"],
            json!({"x":3,"y":2}).to_string()
        );
        reply.state = json!({"reasoning_content":"retain", "arguments":{"a":"original","b":"{}"}});
        assert!(set_call_argument(&mut reply, 1, "y", json!(4)));
        assert!(!set_call_argument(&mut reply, 2, "y", json!(9)));
        assert_eq!(reply.state["reasoning_content"], "retain");
        assert_eq!(reply.state["arguments"]["a"], "original");
        assert_eq!(
            reply.state["arguments"]["b"],
            json!({"x":3,"y":4}).to_string()
        );
    }
}
