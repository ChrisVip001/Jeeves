//! Cards shown on the phone and the replies their buttons carry back.
use crate::workbench::DecisionReply;
use serde_json::{Value, json};

/// Longer requests are answered at the computer. Nobody can approve a command
/// that the card shows only in part.
const SHOWN: usize = 4000;

pub(crate) struct Answer {
    pub session: String,
    pub reply: DecisionReply,
}

/// The delivery body for a held session.
pub(crate) fn decision(session: &str, title: &str, cwd: &str, decision: &Value) -> Value {
    json!({"kind":"decision", "session":session, "title":title, "cwd":cwd, "decision":decision})
}

fn plain(text: &str) -> Value {
    json!({"tag":"div", "text":{"tag":"plain_text", "content":text}})
}

fn cut(text: &str) -> String {
    let mut short: String = text.chars().take(SHOWN).collect();
    if short.len() < text.len() {
        short.push('…');
    }
    short
}

fn button(label: &str, style: &str, session: &str, id: &Value, action: &str, text: &str) -> Value {
    json!({
        "tag":"button", "type":style, "text":{"tag":"plain_text", "content":label},
        "behaviors":[{"type":"callback", "value":{
            "session":session, "id":id, "action":action, "text":text,
        }}],
    })
}

pub(super) fn render(body: &Value) -> Value {
    let (title, color, elements) = if body["kind"] == "decision" {
        let (title, elements) = request(body);
        (title, "orange", elements)
    } else {
        let text = body["text"].as_str().unwrap_or_default();
        ("Jeeves", "blue", vec![plain(&cut(text))])
    };
    json!({
        "schema":"2.0",
        "header":{"template":color, "title":{"tag":"plain_text", "content":title}},
        "body":{"elements":elements},
    })
}

fn request(body: &Value) -> (&'static str, Vec<Value>) {
    let session = body["session"].as_str().unwrap_or_default();
    let field = |name: &str| body[name].as_str().unwrap_or_default();
    let ask = &body["decision"];
    let id = &ask["id"];
    let prompt = ask["prompt"].as_str().unwrap_or_default();
    let commands: Vec<&str> = ask["commands"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|call| call["command"].as_str().unwrap_or_default())
        .collect();
    let commands = commands.join("\n");
    let complete = prompt.chars().count() + commands.chars().count() <= SHOWN;
    let mut elements = vec![
        plain(&format!("{}\n{}", field("title"), field("cwd"))),
        plain(&cut(prompt)),
    ];
    if !commands.is_empty() {
        elements.push(plain(&cut(&commands)));
    }
    if !complete {
        elements.push(plain("内容过长，无法完整显示。请在电脑上查看后再决定。"));
    }
    let tap = |label, style, action, text| button(label, style, session, id, action, text);
    let title = match ask["kind"].as_str() {
        Some("approval") => {
            if complete {
                elements.push(tap("批准一次", "primary", "approve", ""));
            }
            "需要你批准"
        }
        Some("review") => {
            if complete {
                elements.push(tap("接受", "primary", "accept", ""));
            }
            "需要你验收"
        }
        _ => {
            for option in ask["options"].as_array().into_iter().flatten() {
                let option = option.as_str().unwrap_or_default();
                elements.push(tap(option, "default", "answer", option));
            }
            let mut submit = tap("回复", "primary", "answer", "");
            submit["name"] = json!("submit");
            submit["form_action_type"] = json!("submit");
            elements.push(json!({"tag":"form", "name":"reply", "elements":[
                {"tag":"input", "name":"text", "required":true,
                 "placeholder":{"tag":"plain_text", "content":"输入回复"}},
                submit,
            ]}));
            "Jeeves 在问你"
        }
    };
    elements.push(tap("拒绝", "danger", "decline", ""));
    (title, elements)
}

pub(super) fn answer(action: &Value) -> Option<Answer> {
    let value = &action["value"];
    let text = action["form_value"]["text"]
        .as_str()
        .or(value["text"].as_str())
        .unwrap_or_default();
    let reply = json!({"id":value["id"], "action":value["action"], "text":text});
    let reply: DecisionReply = serde_json::from_value(reply).ok()?;
    // A session-wide approval is only granted at the computer.
    (reply.action != crate::workbench::DecisionAction::ApproveSession).then_some(Answer {
        session: value["session"].as_str()?.to_owned(),
        reply,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(card: &Value) -> Vec<&str> {
        let elements = card["body"]["elements"].as_array().unwrap();
        elements
            .iter()
            .filter(|e| e["tag"] == "button")
            .map(|e| e["text"]["content"].as_str().unwrap())
            .collect()
    }

    #[test]
    fn a_command_that_does_not_fit_cannot_be_approved_from_the_phone() {
        let card = |command: String| {
            render(&decision(
                "s",
                "Deploy",
                "/w",
                &json!({
                    "id":"d", "kind":"approval", "prompt":"Allow?", "commands":[{"command":command}],
                }),
            ))
        };
        assert_eq!(labels(&card("git push".into())), ["批准一次", "拒绝"]);
        assert_eq!(labels(&card("长".repeat(SHOWN))), ["拒绝"]);
    }

    #[test]
    fn replies_carry_typed_text_but_never_a_session_wide_grant() {
        let value = |action: &str| json!({"session":"s", "id":"d", "action":action, "text":""});
        let typed = json!({"value":value("answer"), "form_value":{"text":"CSV"}});
        assert_eq!(answer(&typed).unwrap().reply.text, "CSV");
        assert_eq!(
            answer(&json!({"value":value("approve")})).unwrap().session,
            "s"
        );
        assert!(answer(&json!({"value":value("approve_session")})).is_none());
        assert!(answer(&json!({"value":value("grant")})).is_none());
        assert!(answer(&json!({})).is_none());
    }
}
