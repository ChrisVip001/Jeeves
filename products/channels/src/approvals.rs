//! Interactive approval cards and answer routing for chat channels.
use anyhow::Result;
use jeeves_protocol::{AgentTaskView, ApprovalRequestedNotification, InteractionSource};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub const NOT_ALLOWED: &str =
    "You are not allowed to confirm this; only the listed dispatchers can.";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalAction {
    pub jeeves: String,
    pub turn_id: String,
    pub request_id: String,
    pub approved: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bind_to_sender: Option<bool>,
}

pub fn approval_action_of(value: &Value) -> Option<ApprovalAction> {
    let obj = value.as_object()?;
    if obj.get("jeeves")?.as_str()? != "approval" {
        return None;
    }
    let turn_id = obj.get("turnId")?.as_str()?.to_string();
    let request_id = obj.get("requestId")?.as_str()?.to_string();
    let approved = obj.get("approved")?.as_bool()?;
    let version = match obj.get("version") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let n = v.as_i64()?;
            if n < 1 || n > i64::from(i32::MAX) {
                return None;
            }
            Some(n as i32)
        }
    };
    let bind_to_sender = match obj.get("bindToSender") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(true)) if version.is_some() => Some(true),
        _ => return None,
    };
    Some(ApprovalAction {
        jeeves: "approval".into(),
        turn_id,
        request_id,
        approved,
        version,
        bind_to_sender,
    })
}

pub fn approval_reply_text(request: &ApprovalRequestedNotification) -> String {
    let key = format!("{} v{}", request.request_id, request.version);
    format!("也可回复「批准 {key}」或「拒绝 {key}」。群聊请同时 @机器人。")
}

fn code(text: &str) -> String {
    format!("```\n{}\n```", text.replace("```", "ˋˋˋ"))
}

pub fn approval_card(
    request: &ApprovalRequestedNotification,
    task: Option<&AgentTaskView>,
    bind_to_sender: bool,
) -> Value {
    let minutes = ((request.expires_in_ms as f64) / 60_000.0).round().max(1.0) as i64;
    let mut lines = Vec::new();
    if let Some(task) = task {
        lines.push(format!("**Task:** {}", task.title));
    }
    lines.push(format!("**Wants to run:** {}", request.tool));
    lines.push(code(&request.args_preview));
    lines.push(format!("**Why it asks:** {}", request.reason));
    if bind_to_sender {
        let secs = ((request.expires_in_ms as f64) / 1000.0).ceil().max(1.0) as i64;
        lines.push(format!("原发起人可在 {secs} 秒内确认一次。"));
        lines.push(approval_reply_text(request));
    } else {
        lines.push(format!(
            "No answer within {minutes} min counts as a no. Only listed dispatchers can answer, once."
        ));
    }

    let button = |label: &str, kind: &str, approved: bool| {
        let action = ApprovalAction {
            jeeves: "approval".into(),
            turn_id: request.turn_id.clone(),
            request_id: request.request_id.clone(),
            approved,
            version: Some(request.version),
            bind_to_sender: bind_to_sender.then_some(true),
        };
        json!({
            "tag": "button",
            "text": { "tag": "plain_text", "content": label },
            "type": kind,
            "value": action,
        })
    };

    json!({
        "config": { "wide_screen_mode": true },
        "header": {
            "template": "orange",
            "title": { "tag": "plain_text", "content": "Jeeves needs your confirmation" }
        },
        "elements": [
            { "tag": "div", "text": { "tag": "lark_md", "content": lines.join("\n") } },
            {
                "tag": "action",
                "actions": [
                    button(if bind_to_sender { "批准一次" } else { "Approve once" }, "primary", true),
                    button(if bind_to_sender { "拒绝" } else { "Deny" }, "danger", false),
                ]
            }
        ]
    })
}

#[derive(Clone, Debug)]
pub struct ApprovalOrigin {
    pub source: Option<InteractionSource>,
    pub task: Option<AgentTaskView>,
    pub bind_to_sender: bool,
}

#[derive(Clone, Debug)]
pub struct ApprovalAnswer {
    pub accepted: bool,
    pub answered_by: Option<String>,
}

pub fn answer_line(action: &ApprovalAction, answer: &ApprovalAnswer, who: &str) -> String {
    if !answer.accepted {
        return match answer.answered_by.as_deref() {
            None => "This request was already answered or has expired; nothing changed.".into(),
            Some(first) => format!("Already answered by {first}; nothing changed."),
        };
    }
    if action.approved {
        format!("Approved once by {who}.")
    } else {
        format!("Denied by {who}.")
    }
}

pub trait RelayDeps: Send + Sync {
    fn locate<'a>(
        &'a self,
        turn_id: &'a str,
        request_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<ApprovalOrigin>>>;
    fn send_card<'a>(
        &'a self,
        chat_id: &'a str,
        message_id: &'a str,
        card: Value,
    ) -> BoxFuture<'a, Result<()>>;
    fn send_origin_approval<'a>(
        &'a self,
        source: &'a InteractionSource,
        request: &'a ApprovalRequestedNotification,
    ) -> BoxFuture<'a, Result<()>>;
    fn on_log(&self, text: &str);
}

#[derive(Clone)]
pub struct ApprovalRelay {
    deps: Arc<dyn RelayDeps>,
    asked: Arc<Mutex<HashSet<String>>>,
}

impl ApprovalRelay {
    pub fn new(deps: Arc<dyn RelayDeps>) -> Self {
        Self {
            deps,
            asked: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    pub fn notify(&self, request: ApprovalRequestedNotification) {
        let key = format!("{}:{}", request.request_id, request.version);
        {
            let mut asked = self.asked.lock().expect("relay asked lock");
            if !asked.insert(key.clone()) {
                return;
            }
        }
        let asked_cleanup = Arc::clone(&self.asked);
        let ttl = Duration::from_millis(request.expires_in_ms.max(0) as u64);
        tokio::spawn(async move {
            tokio::time::sleep(ttl).await;
            asked_cleanup.lock().expect("relay asked lock").remove(&key);
        });

        let deps = Arc::clone(&self.deps);
        tokio::spawn(async move {
            let outcome: Result<()> = async {
                let Some(origin) = deps.locate(&request.turn_id, &request.request_id).await? else {
                    return Ok(());
                };
                let Some(source) = origin.source else {
                    return Ok(());
                };
                if source.channel != "lark" {
                    return Ok(());
                }
                if origin.bind_to_sender {
                    deps.send_origin_approval(&source, &request).await?;
                    return Ok(());
                }
                let card = approval_card(&request, origin.task.as_ref(), false);
                deps.send_card(&source.chat_id, &source.message_id, card)
                    .await?;
                Ok(())
            }
            .await;
            if let Err(error) = outcome {
                deps.on_log(&format!(
                    "could not deliver approval request {}: {error}",
                    request.request_id
                ));
            }
        });
    }
}
