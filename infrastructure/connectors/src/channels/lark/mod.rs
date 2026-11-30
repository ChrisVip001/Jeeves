//! Lark (Feishu) long-connection adapter: message dispatch, group @ detection, approvals and reporting.
pub mod api;
pub mod ws;

use crate::channels::approvals::{
    NOT_ALLOWED, answer_line, approval_action_of, approval_card, approval_reply_text,
};
use crate::channels::bridge::{JeevesBridge, explain};
use crate::channels::channel::{
    ChannelCapabilities, ChannelProbe, ChannelTarget, OutboundMessage, ProbeState, SendReceipt,
};
use crate::channels::lark::api::{LarkHttp, LarkMention};
use crate::channels::lark_inbox::LarkInbox;
use crate::channels::shared::{Allowlist, ApprovalReply, parse_approval_reply, split_message};
use anyhow::{Result, bail};
use jeeves_protocol::{ApprovalRequestedNotification, InteractionSource, TaskWakeParams};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, watch};

pub const MESSAGE_LIMIT: usize = 30_000;
const MESSAGE_EVENT: &str = "im.message.receive_v1";
const CARD_EVENT: &str = "card.action.trigger";
const MAX_PAUSE_MS: u64 = 30_000;

#[derive(Clone, Debug)]
pub struct LarkOptions {
    pub app_id: String,
    pub app_secret: String,
    pub allow: Vec<String>,
    pub claim: bool,
    pub dispatchers: Vec<String>,
    pub lark_domain: bool,
}

struct OriginApproval {
    source: InteractionSource,
    request: ApprovalRequestedNotification,
    expires_at: Instant,
}

pub struct LarkAdapter {
    pub app_id: String,
    allow: Allowlist,
    dispatchers: HashSet<String>,
    pub(crate) http: LarkHttp,
    pub(crate) inbox: LarkInbox,
    pub(crate) service: AtomicI32,
    seq: AtomicU64,
    stopped: AtomicBool,
    stop_tx: watch::Sender<bool>,
    pub(crate) stop_rx: watch::Receiver<bool>,
    processing: Arc<Mutex<HashSet<String>>>,
    warned_self: AtomicBool,
    origin_approvals: Arc<Mutex<HashMap<String, OriginApproval>>>,
    bridge: Arc<JeevesBridge>,
    on_log: Arc<dyn Fn(&str) + Send + Sync>,
}

impl LarkAdapter {
    pub fn new(
        options: LarkOptions,
        inbox: LarkInbox,
        bridge: Arc<JeevesBridge>,
        on_log: Arc<dyn Fn(&str) + Send + Sync>,
    ) -> Arc<Self> {
        let (stop_tx, stop_rx) = watch::channel(false);
        Arc::new(Self {
            app_id: options.app_id.clone(),
            allow: Allowlist::new(&options.allow, options.claim),
            dispatchers: options.dispatchers.into_iter().collect(),
            http: LarkHttp::new(options.app_id, options.app_secret, options.lark_domain),
            inbox,
            service: AtomicI32::new(0),
            seq: AtomicU64::new(0),
            stopped: AtomicBool::new(false),
            stop_tx,
            stop_rx,
            processing: Arc::new(Mutex::new(HashSet::new())),
            warned_self: AtomicBool::new(false),
            origin_approvals: Arc::new(Mutex::new(HashMap::new())),
            bridge,
            on_log,
        })
    }

    pub fn capabilities(&self) -> ChannelCapabilities {
        ChannelCapabilities {
            markdown: true,
            buttons: true,
            edit_message: false,
            files: false,
            max_text_len: MESSAGE_LIMIT,
            groups: true,
        }
    }

    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Relaxed);
        let _ = self.stop_tx.send(true);
    }

    pub(crate) fn next_seq(&self) -> u64 {
        self.seq.fetch_add(1, Ordering::Relaxed) + 1
    }

    pub(crate) fn log(&self, text: &str) {
        (self.on_log)(text);
    }

    pub async fn run(self: &Arc<Self>) {
        let mut failures = 0u32;
        while !self.stopped.load(Ordering::Relaxed) {
            match ws::connect_once(self).await {
                Ok(()) => {
                    failures = 0;
                    if self.stopped.load(Ordering::Relaxed) {
                        return;
                    }
                    failures += 1;
                    self.pause("the long connection dropped", failures, None)
                        .await;
                }
                Err(error) => {
                    if self.stopped.load(Ordering::Relaxed) {
                        return;
                    }
                    failures += 1;
                    self.pause(
                        "the long connection failed",
                        failures,
                        Some(&error.to_string()),
                    )
                    .await;
                }
            }
        }
    }

    async fn pause(&self, reason: &str, failures: u32, detail: Option<&str>) {
        let wait_ms = (1000u64 << failures.min(5)).min(MAX_PAUSE_MS);
        let suffix = detail.map(|d| format!("：{d}")).unwrap_or_default();
        self.log(&format!(
            "{reason} (failure {failures}); reconnecting in {} s{suffix}",
            wait_ms / 1000
        ));
        let deadline = Instant::now() + Duration::from_millis(wait_ms);
        while !self.stopped.load(Ordering::Relaxed) && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    pub(crate) fn drain_inbox(self: &Arc<Self>, key: Option<String>) {
        let this = Arc::clone(self);
        tokio::spawn(async move {
            let ready = match this.inbox.ready(key.as_deref()).await {
                Ok(ids) => ids,
                Err(error) => {
                    this.log(&format!("event inbox unavailable: {error}"));
                    return;
                }
            };
            for id in ready {
                {
                    let mut proc = this.processing.lock().await;
                    if !proc.insert(id.clone()) {
                        continue;
                    }
                }
                let runner = Arc::clone(&this);
                tokio::spawn(async move {
                    if let Err(error) = runner.deliver(&id).await {
                        runner.log(&format!("admitted event retained for recovery: {error}"));
                    }
                    runner.processing.lock().await.remove(&id);
                });
            }
        });
    }

    async fn deliver(self: &Arc<Self>, id: &str) -> Result<()> {
        let body = self.inbox.body(id).await?;
        let Ok(event) = serde_json::from_slice::<Value>(&body) else {
            self.log("the event is not JSON; dropped");
            self.inbox.finish(id).await?;
            return Ok(());
        };
        if !event.is_object() {
            self.log("invalid event envelope; dropped");
        } else {
            self.dispatch(&event).await;
        }
        self.inbox.finish(id).await?;
        Ok(())
    }

    pub async fn dispatch(self: &Arc<Self>, event: &Value) {
        let event_type = event
            .get("header")
            .and_then(|h| h.get("event_type"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if event_type == CARD_EVENT {
            self.card_clicked(event).await;
            return;
        }
        if event_type != MESSAGE_EVENT {
            return;
        }
        let Some(inner) = event.get("event") else {
            return;
        };
        let Some(message) = inner.get("message") else {
            return;
        };
        let Some(sender) = inner.get("sender") else {
            return;
        };
        let sender_type = sender
            .get("sender_type")
            .and_then(Value::as_str)
            .unwrap_or("");
        if sender_type == "app" || sender_type == "bot" {
            return;
        }
        let open_id = sender
            .get("sender_id")
            .and_then(|s| s.get("open_id"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let chat_id = message.get("chat_id").and_then(Value::as_str).unwrap_or("");
        if open_id.is_empty() || chat_id.is_empty() {
            self.log("the event carries neither open_id nor chat_id; dropped");
            return;
        }
        if self.allow.claiming {
            self.log(&format!("claim candidate: {open_id}"));
            return;
        }
        if !self.allow.allows(open_id) {
            self.log(&format!("outside the allowlist, not answering: {open_id}"));
            return;
        }
        let chat_type = message
            .get("chat_type")
            .and_then(Value::as_str)
            .unwrap_or("p2p");
        let in_group = chat_type != "p2p";
        let mentions: Vec<LarkMention> = message
            .get("mentions")
            .and_then(|m| serde_json::from_value(m.clone()).ok())
            .unwrap_or_default();
        if in_group && !self.mentions_me(&mentions).await {
            return;
        }
        let msg_type = message
            .get("message_type")
            .and_then(Value::as_str)
            .unwrap_or("");
        let raw_content = message.get("content").and_then(Value::as_str).unwrap_or("");
        let text = if msg_type == "text" {
            strip_mention_keys(&text_of(raw_content))
        } else {
            String::new()
        };
        if text.is_empty() {
            let _ = self
                .say(
                    chat_id,
                    "I cannot read this one — text only for now; images, voice and files are not wired up yet.",
                    None,
                )
                .await;
            return;
        }
        if self.answer_text_approval(chat_id, open_id, &text).await {
            return;
        }
        let message_id = message
            .get("message_id")
            .and_then(Value::as_str)
            .unwrap_or("");
        if !message_id.is_empty() {
            let wake_params = TaskWakeParams {
                source_key: format!("lark:{message_id}"),
                source: "lark".into(),
                event_key: chat_id.to_string(),
                data: json!({ "text": text, "senderId": open_id, "chatId": chat_id }),
            };
            match self.bridge.wake(wake_params).await {
                Ok(res) if res.duplicate => {
                    self.log("wake: this message was already delivered; skipped");
                    return;
                }
                Ok(res) if res.woken => {
                    self.log("wake: delivered to the task waiting for this chat");
                    let _ = self
                        .say(
                            chat_id,
                            "Got it. I passed that to the task that was waiting for it.",
                            None,
                        )
                        .await;
                    return;
                }
                Ok(_) => {}
                Err(error) => {
                    self.log(&format!(
                        "wake failed, treating it as a normal message: {error}"
                    ));
                }
            }
        }
        let conversation = format!("lark:{chat_id}");
        self.log("Text message accepted; forwarding to Jeeves");
        let origin = InteractionSource {
            channel: "lark".into(),
            account_id: Some(self.app_id.clone()),
            chat_id: chat_id.to_string(),
            message_id: message_id.to_string(),
            sender_id: open_id.to_string(),
        };
        let is_dispatcher = in_group && self.dispatchers.contains(open_id);
        let origin_approval_source = if !is_dispatcher && self.can_approve_own_turn(open_id) {
            Some(origin.clone())
        } else {
            None
        };
        let req_id = (!message_id.is_empty()).then(|| format!("lark_{message_id}"));
        let reply = match self
            .bridge
            .ask(
                &conversation,
                &text,
                Some(origin),
                req_id.as_deref(),
                origin_approval_source,
                None,
            )
            .await
        {
            Ok(outcome) => outcome.reply,
            Err(error) => explain(&error),
        };
        if self.say(chat_id, &reply, None).await {
            self.log("Reply delivered to Feishu");
        }
    }

    pub async fn request_origin_approval(
        self: &Arc<Self>,
        source: &InteractionSource,
        request: &ApprovalRequestedNotification,
    ) {
        if !self.can_approve_own_turn(&source.sender_id) || request.expires_in_ms <= 0 {
            return;
        }
        let key = format!("{} v{}", request.request_id, request.version);
        let ttl = Duration::from_millis(request.expires_in_ms as u64);
        {
            let mut map = self.origin_approvals.lock().await;
            map.insert(
                key.clone(),
                OriginApproval {
                    source: source.clone(),
                    request: request.clone(),
                    expires_at: Instant::now() + ttl,
                },
            );
        }
        let approvals = Arc::clone(&self.origin_approvals);
        let key_cleanup = key.clone();
        tokio::spawn(async move {
            tokio::time::sleep(ttl).await;
            let mut map = approvals.lock().await;
            if let Some(entry) = map.get(&key_cleanup)
                && Instant::now() >= entry.expires_at
            {
                map.remove(&key_cleanup);
            }
        });
        let card = approval_card(request, None, true);
        if let Err(error) = self
            .send_card(&source.chat_id, &source.message_id, &card)
            .await
        {
            self.log(&format!(
                "Approval card {} could not be sent: {error}",
                request.request_id
            ));
            let msg = [
                format!(
                    "Jeeves 请求确认一次操作（{} 秒内有效）",
                    ((request.expires_in_ms as f64) / 1000.0).ceil() as i64
                ),
                format!("工具 {}", request.tool),
                request.args_preview.clone(),
                request.reason.clone(),
                approval_reply_text(request),
            ]
            .join("\n");
            let reply_to = (!source.message_id.is_empty()).then_some(source.message_id.as_str());
            if self.say(&source.chat_id, &msg, reply_to).await {
                self.log(&format!(
                    "Text approval request {} delivered to Feishu",
                    request.request_id
                ));
            }
        } else {
            self.log(&format!(
                "Approval card {} delivered to Feishu",
                request.request_id
            ));
        }
    }

    fn can_approve_own_turn(&self, sender_id: &str) -> bool {
        self.allow.is_sole_member(sender_id)
            || (self.allow.restricted()
                && self.allow.allows(sender_id)
                && self.dispatchers.contains(sender_id))
    }

    async fn answer_text_approval(&self, chat_id: &str, sender_id: &str, text: &str) -> bool {
        let normalised = text.replacen("批准 ", "1 ", 1).replacen("拒绝 ", "2 ", 1);
        let Some(reply) = parse_approval_reply(&normalised) else {
            return false;
        };
        if !reply.request_id.starts_with("ap-") {
            return false;
        }
        self.answer_origin_approval(chat_id, sender_id, &reply, None, None)
            .await;
        true
    }

    async fn answer_origin_approval(
        &self,
        chat_id: &str,
        sender_id: &str,
        reply: &ApprovalReply,
        card_turn_id: Option<&str>,
        card_message_id: Option<&str>,
    ) {
        let key = format!("{} v{}", reply.request_id, reply.version);
        let pending = {
            let map = self.origin_approvals.lock().await;
            map.get(&key).map(|p| {
                (
                    p.expires_at,
                    p.source.chat_id.clone(),
                    p.source.sender_id.clone(),
                    p.request.turn_id.clone(),
                    p.request.request_id.clone(),
                    p.request.version,
                )
            })
        };
        let Some((expires_at, p_chat, p_sender, turn_id, request_id, version)) = pending else {
            let _ = self
                .say(
                    chat_id,
                    "当前对话中没有可由你确认的这条请求，可能已处理或过期。",
                    card_message_id,
                )
                .await;
            return;
        };
        if expires_at <= Instant::now()
            || p_chat != chat_id
            || p_sender != sender_id
            || !self.can_approve_own_turn(sender_id)
            || card_turn_id.is_some_and(|t| t != turn_id)
        {
            let _ = self
                .say(
                    chat_id,
                    "当前对话中没有可由你确认的这条请求，可能已处理或过期。",
                    card_message_id,
                )
                .await;
            return;
        }
        match self
            .bridge
            .answer_approval_detailed(
                &turn_id,
                &request_id,
                reply.approved,
                &format!("lark:{sender_id}"),
                Some(version),
            )
            .await
        {
            Ok(answer) => {
                self.origin_approvals.lock().await.remove(&key);
                let msg = if answer.accepted {
                    if reply.approved {
                        "已批准本次操作。"
                    } else {
                        "已拒绝本次操作。"
                    }
                } else {
                    "这条请求已处理或过期。"
                };
                let _ = self.say(chat_id, msg, card_message_id).await;
            }
            Err(error) => {
                self.log(&format!("approval answer failed: {error}"));
                let _ = self
                    .say(
                        chat_id,
                        "审批未确认送达，请检查请求状态后再试。",
                        card_message_id,
                    )
                    .await;
            }
        }
    }

    async fn card_clicked(&self, event: &Value) {
        let Some(action_val) = event
            .get("event")
            .and_then(|e| e.get("action"))
            .and_then(|a| a.get("value"))
        else {
            return;
        };
        let Some(action) = approval_action_of(action_val) else {
            return;
        };
        let who = event
            .get("event")
            .and_then(|e| e.get("operator"))
            .and_then(|o| o.get("open_id"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let chat_id = event
            .get("event")
            .and_then(|e| e.get("context"))
            .and_then(|c| c.get("open_chat_id"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let card_id = event
            .get("event")
            .and_then(|e| e.get("context"))
            .and_then(|c| c.get("open_message_id"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if chat_id.is_empty() {
            self.log("a card click carries no chat id; dropped");
            return;
        }
        let reply_to = (!card_id.is_empty()).then_some(card_id);
        if action.bind_to_sender == Some(true)
            && let Some(version) = action.version
        {
            self.answer_origin_approval(
                chat_id,
                who,
                &ApprovalReply {
                    request_id: action.request_id.clone(),
                    version,
                    approved: action.approved,
                },
                Some(&action.turn_id),
                reply_to,
            )
            .await;
            return;
        }
        if !self.dispatchers.contains(who) {
            self.log(&format!(
                "a card click from {}, not a dispatcher; not answered",
                if who.is_empty() {
                    "someone unknown"
                } else {
                    who
                }
            ));
            let _ = self.say(chat_id, NOT_ALLOWED, reply_to).await;
            return;
        }
        let line = match self
            .bridge
            .answer_approval_detailed(
                &action.turn_id,
                &action.request_id,
                action.approved,
                &format!("lark:{who}"),
                action.version,
            )
            .await
        {
            Ok(answer) => answer_line(&action, &answer, &format!("<at user_id=\"{who}\"></at>")),
            Err(error) => format!("the answer did not reach Jeeves: {error}"),
        };
        let _ = self.say(chat_id, &line, reply_to).await;
    }

    async fn mentions_me(&self, mentions: &[LarkMention]) -> bool {
        if mentions.is_empty() {
            return false;
        }
        let Some(bot_id) = self.http.bot_open_id(&*self.on_log).await else {
            if !self.warned_self.swap(true, Ordering::Relaxed) {
                self.log("cannot ask for the bot's own open_id — in a group it has to go by «an @ means me», so it may answer an @ aimed at someone else");
            }
            return true;
        };
        mentions
            .iter()
            .any(|m| m.id.as_ref().and_then(|i| i.open_id.as_deref()) == Some(bot_id.as_str()))
    }

    pub async fn say(&self, chat_id: &str, text: &str, reply_to: Option<&str>) -> bool {
        for chunk in split_message(text, MESSAGE_LIMIT) {
            if let Err(error) = self
                .http
                .post(chat_id, "text", &json!({ "text": chunk }), reply_to)
                .await
            {
                self.log(&format!("sending the message failed: {error}"));
                return false;
            }
        }
        true
    }

    pub async fn send(&self, to: &ChannelTarget, message: &OutboundMessage) -> SendReceipt {
        let ok = self
            .say(&to.chat_id, &message.text, to.reply_to.as_deref())
            .await;
        SendReceipt {
            ok,
            message_id: None,
            error: (!ok).then(|| "the message did not go out".into()),
        }
    }

    pub async fn report(&self, chat_id: &str, message_id: &str, text: &str) -> Result<String> {
        let reply_to = (!message_id.is_empty()).then_some(message_id);
        let id = self
            .http
            .post(chat_id, "text", &json!({ "text": text }), reply_to)
            .await?;
        match id {
            Some(id) if !id.is_empty() => Ok(id),
            _ => bail!("Feishu returned no message ID for the notice"),
        }
    }

    pub async fn send_card(&self, chat_id: &str, message_id: &str, card: &Value) -> Result<()> {
        let reply_to = (!message_id.is_empty()).then_some(message_id);
        let _ = self
            .http
            .post(chat_id, "interactive", card, reply_to)
            .await?;
        Ok(())
    }

    pub async fn probe(&self) -> ChannelProbe {
        ChannelProbe {
            id: "lark".into(),
            state: if self.stopped.load(Ordering::Relaxed) {
                ProbeState::Offline
            } else {
                ProbeState::Unknown
            },
            detail: None,
        }
    }
}

pub fn strip_mention_keys(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(idx) = rest.find("@_user_") {
        out.push_str(&rest[..idx]);
        let after = &rest[idx + "@_user_".len()..];
        let digits = after.bytes().take_while(|b| b.is_ascii_digit()).count();
        if digits > 0 {
            rest = &after[digits..];
        } else {
            out.push_str("@_user_");
            rest = after;
        }
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn text_of(content: &str) -> String {
    if content.is_empty() {
        return String::new();
    }
    serde_json::from_str::<Value>(content)
        .ok()
        .and_then(|v| v.get("text").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default()
}
