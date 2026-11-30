//! Telegram Bot API long-polling adapter with inline-keyboard approval prompts.
use crate::channels::approvals::ApprovalAnswer;
use crate::channels::bridge::{JeevesBridge, explain};
use crate::channels::channel::{
    ChannelCapabilities, ChannelProbe, ChannelTarget, OutboundMessage, ProbeState, SendReceipt,
};
use crate::channels::shared::{
    Allowlist, ApprovalPromptInput, Dedupe, approval_prompt, source_key, split_message,
};
use anyhow::{Result, bail};
use jeeves_protocol::ApprovalRequestedNotification;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

pub const MESSAGE_LIMIT: usize = 4096;

#[derive(Clone, Debug)]
pub struct TelegramApproval {
    pub turn_id: String,
    pub request_id: String,
    pub version: i32,
    pub approved: bool,
}

#[derive(Clone, Debug)]
pub struct TelegramOptions {
    pub token: String,
    pub allow: Vec<String>,
    pub claim: bool,
    pub api_base: String,
    pub poll_timeout_sec: u64,
    pub offset_file: Option<PathBuf>,
}

impl TelegramOptions {
    pub fn new(token: String, allow: Vec<String>, claim: bool) -> Self {
        Self {
            token,
            allow,
            claim,
            api_base: "https://api.telegram.org".into(),
            poll_timeout_sec: 30,
            offset_file: None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct TgUser {
    pub id: i64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct TgChat {
    pub id: i64,
    #[serde(rename = "type")]
    pub kind: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct TgMessage {
    pub message_id: i64,
    pub from: Option<TgUser>,
    pub chat: TgChat,
    pub text: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct TgCallbackQuery {
    pub id: String,
    pub from: TgUser,
    pub data: Option<String>,
    pub message: Option<TgMessage>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct TgUpdate {
    pub update_id: i64,
    pub message: Option<TgMessage>,
    pub callback_query: Option<TgCallbackQuery>,
}

#[derive(Clone, Debug)]
struct PendingKey {
    turn_id: String,
    request_id: String,
    version: i32,
}

pub struct TelegramAdapter {
    token: String,
    allow: Allowlist,
    base: String,
    http: Client,
    poll_sec: u64,
    offset_file: Option<PathBuf>,
    offset: AtomicI64,
    seen: Mutex<Dedupe>,
    pending: Mutex<HashMap<String, PendingKey>>,
    next_key: AtomicI64,
    stopped: AtomicBool,
    bridge: Arc<JeevesBridge>,
}

impl TelegramAdapter {
    pub fn new(options: TelegramOptions, bridge: Arc<JeevesBridge>) -> Self {
        let initial_offset = options
            .offset_file
            .as_deref()
            .and_then(read_offset)
            .unwrap_or(0);
        Self {
            token: options.token,
            allow: Allowlist::new(&options.allow, options.claim),
            base: options.api_base.trim_end_matches('/').to_string(),
            http: Client::new(),
            poll_sec: options.poll_timeout_sec,
            offset_file: options.offset_file,
            offset: AtomicI64::new(initial_offset),
            seen: Mutex::new(Dedupe::default()),
            pending: Mutex::new(HashMap::new()),
            next_key: AtomicI64::new(1),
            stopped: AtomicBool::new(false),
            bridge,
        }
    }

    pub fn capabilities(&self) -> ChannelCapabilities {
        ChannelCapabilities {
            markdown: false,
            buttons: true,
            edit_message: true,
            files: false,
            max_text_len: MESSAGE_LIMIT,
            groups: false,
        }
    }

    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Relaxed);
    }

    async fn api<T: serde::de::DeserializeOwned>(&self, method: &str, body: Value) -> Result<T> {
        let url = format!("{}/bot{}/{}", self.base, self.token, method);
        let resp = self.http.post(&url).json(&body).send().await?;
        let status = resp.status();
        let json: Value = resp.json().await?;
        if !json.get("ok").and_then(Value::as_bool).unwrap_or(false) {
            let desc = json
                .get("description")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| status.to_string());
            bail!("{method}: {desc}");
        }
        let result = json.get("result").cloned().unwrap_or(Value::Null);
        Ok(serde_json::from_value(result)?)
    }

    pub async fn run(&self) {
        let mut delay_ms = 1000u64;
        while !self.stopped.load(Ordering::Relaxed) {
            let offset = self.offset.load(Ordering::Relaxed);
            match self
                .api::<Vec<TgUpdate>>(
                    "getUpdates",
                    json!({
                        "offset": offset,
                        "timeout": self.poll_sec,
                        "allowed_updates": ["message", "callback_query"],
                    }),
                )
                .await
            {
                Ok(updates) => {
                    delay_ms = 1000;
                    for update in updates {
                        let update_id = update.update_id;
                        if let Err(error) = self.handle_update(update).await {
                            eprintln!("[telegram] an update was not handled: {error}");
                        }
                        let next = update_id + 1;
                        self.offset.store(next, Ordering::Relaxed);
                        if let Some(path) = &self.offset_file {
                            write_offset(path, next);
                        }
                    }
                }
                Err(error) => {
                    eprintln!(
                        "[telegram] getUpdates failed ({error}); retrying in {}s",
                        delay_ms / 1000
                    );
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                    delay_ms = (delay_ms * 2).min(30_000);
                }
            }
        }
    }

    pub async fn handle_update(&self, update: TgUpdate) -> Result<()> {
        {
            let mut seen = self.seen.lock().await;
            if !seen.claim(
                &source_key("telegram", &format!("u{}", update.update_id)),
                Instant::now(),
            ) {
                eprintln!("[telegram] this update was handled a moment ago; skipped");
                return Ok(());
            }
        }
        if let Some(query) = update.callback_query {
            return self.clicked(query).await;
        }
        let Some(message) = update.message else {
            return Ok(());
        };
        let Some(user) = message.from else {
            return Ok(());
        };
        let user_id = user.id.to_string();
        let Some(text) = message.text else {
            return Ok(());
        };
        if self.allow.claiming {
            eprintln!("[telegram] claim candidate: {user_id}");
            return Ok(());
        }
        if !self.allow.allows(&user_id) {
            eprintln!("[telegram] outside the allowlist, not answering: {user_id}");
            return Ok(());
        }
        if message.chat.kind.as_deref().is_some_and(|k| k != "private") {
            eprintln!("[telegram] a group message; only direct chats are answered for now");
            return Ok(());
        }
        let reply = match self
            .bridge
            .ask(
                &format!("telegram:{user_id}"),
                &text,
                None,
                Some(&format!("telegram:{}", update.update_id)),
                None,
                None,
            )
            .await
        {
            Ok(outcome) => outcome.reply,
            Err(error) => explain(&error),
        };
        let _ = self
            .send(
                &ChannelTarget {
                    channel: "telegram".into(),
                    chat_id: message.chat.id.to_string(),
                    reply_to: None,
                },
                &OutboundMessage {
                    text: reply,
                    card: None,
                },
            )
            .await;
        Ok(())
    }

    async fn clicked(&self, query: TgCallbackQuery) -> Result<()> {
        let actor = query.from.id.to_string();
        let data = query.data.as_deref().unwrap_or("");
        let mut parts = data.split(':');
        let prefix = parts.next().unwrap_or("");
        let key = parts.next().unwrap_or("");
        let choice = parts.next().unwrap_or("");

        if !self.allow.allows(&actor) || self.allow.claiming {
            let _ = self
                .api::<Value>(
                    "answerCallbackQuery",
                    json!({ "callback_query_id": query.id, "text": "You are not allowed to confirm this." }),
                )
                .await;
            return Ok(());
        }

        let pending = if prefix == "ap" {
            self.pending.lock().await.get(key).cloned()
        } else {
            None
        };
        let Some(pending) = pending else {
            let _ = self
                .api::<Value>(
                    "answerCallbackQuery",
                    json!({
                        "callback_query_id": query.id,
                        "text": "This request was already answered or has expired; nothing changed.",
                    }),
                )
                .await;
            return Ok(());
        };

        let approved = choice == "1";
        let result: ApprovalAnswer = self
            .bridge
            .answer_approval_detailed(
                &pending.turn_id,
                &pending.request_id,
                approved,
                &format!("telegram:{actor}"),
                Some(pending.version),
            )
            .await
            .unwrap_or(ApprovalAnswer {
                accepted: false,
                answered_by: None,
            });
        self.pending.lock().await.remove(key);

        if !result.accepted {
            let note = match result.answered_by.as_deref() {
                None => "This request was already answered or has expired; nothing changed.".into(),
                Some(first) => format!("Already answered by {first}; nothing changed."),
            };
            let _ = self
                .api::<Value>(
                    "answerCallbackQuery",
                    json!({ "callback_query_id": query.id, "text": note }),
                )
                .await;
            if let Some(where_msg) = query.message {
                let _ = self
                    .api::<Value>(
                        "editMessageText",
                        json!({
                            "chat_id": where_msg.chat.id,
                            "message_id": where_msg.message_id,
                            "text": note,
                        }),
                    )
                    .await;
            }
            return Ok(());
        }

        let _ = self
            .api::<Value>(
                "answerCallbackQuery",
                json!({
                    "callback_query_id": query.id,
                    "text": if approved { "Approved once." } else { "Denied." },
                }),
            )
            .await;
        if let Some(where_msg) = query.message {
            let _ = self
                .api::<Value>(
                    "editMessageText",
                    json!({
                        "chat_id": where_msg.chat.id,
                        "message_id": where_msg.message_id,
                        "text": format!("{} by {actor}.", if approved { "Approved once" } else { "Denied" }),
                    }),
                )
                .await;
        }
        Ok(())
    }

    pub async fn send(&self, to: &ChannelTarget, message: &OutboundMessage) -> SendReceipt {
        let mut last = None;
        for chunk in split_message(&message.text, MESSAGE_LIMIT) {
            let mut body = json!({
                "chat_id": to.chat_id,
                "text": chunk,
            });
            if let Some(reply_to) = &to.reply_to
                && let Ok(msg_id) = reply_to.parse::<i64>()
            {
                body["reply_parameters"] = json!({ "message_id": msg_id });
            }
            match self.api::<Value>("sendMessage", body).await {
                Ok(sent) => {
                    last = sent
                        .get("message_id")
                        .and_then(Value::as_i64)
                        .map(|n| n.to_string());
                }
                Err(error) => {
                    return SendReceipt {
                        ok: false,
                        message_id: None,
                        error: Some(error.to_string()),
                    };
                }
            }
        }
        SendReceipt {
            ok: true,
            message_id: last,
            error: None,
        }
    }

    pub async fn send_approval(
        &self,
        chat_id: &str,
        request: &ApprovalRequestedNotification,
    ) -> Result<()> {
        let key = self.next_key.fetch_add(1, Ordering::Relaxed).to_string();
        self.pending.lock().await.insert(
            key.clone(),
            PendingKey {
                turn_id: request.turn_id.clone(),
                request_id: request.request_id.clone(),
                version: request.version,
            },
        );
        let prompt = approval_prompt(
            &ApprovalPromptInput {
                turn_id: request.turn_id.clone(),
                request_id: request.request_id.clone(),
                version: request.version,
                tool: request.tool.clone(),
                args_preview: request.args_preview.clone(),
                reason: request.reason.clone(),
                expires_in_ms: i64::from(request.expires_in_ms),
            },
            true,
        );
        let _ = self
            .api::<Value>(
                "sendMessage",
                json!({
                    "chat_id": chat_id,
                    "text": format!("Jeeves needs your confirmation\n{}", prompt.text),
                    "reply_markup": {
                        "inline_keyboard": [[
                            { "text": "Approve once", "callback_data": format!("ap:{key}:1") },
                            { "text": "Deny", "callback_data": format!("ap:{key}:0") }
                        ]]
                    }
                }),
            )
            .await?;
        Ok(())
    }

    pub async fn probe(&self) -> ChannelProbe {
        match self.api::<Value>("getMe", json!({})).await {
            Ok(_) => ChannelProbe {
                id: "telegram".into(),
                state: ProbeState::Ready,
                detail: None,
            },
            Err(error) => ChannelProbe {
                id: "telegram".into(),
                state: ProbeState::Offline,
                detail: Some(error.to_string()),
            },
        }
    }
}

fn read_offset(path: &Path) -> Option<i64> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn write_offset(path: &Path, next: i64) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Err(error) = std::fs::write(path, next.to_string()) {
        eprintln!("[telegram] could not save the update offset: {error}");
    }
}
