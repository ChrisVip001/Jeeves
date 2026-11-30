//! Platform-agnostic bridge connecting channel adapters to the Jeeves Runtime.
use crate::channels::approvals::{ApprovalAnswer, ApprovalOrigin};
use crate::channels::runtime_client::{RpcCallError, RuntimeClient};
use anyhow::Result;
use jeeves_protocol::{
    ApprovalPendingResponse, ApprovalRequestedNotification, ApprovalRespondParams,
    ApprovalRespondResponse, ChannelNotice, ChannelNoticeAck, ChannelNoticeClaim,
    ChannelNoticeResponse, InteractionSource, ServerNotification, TaskUpdatedNotification,
    TaskWakeParams, TaskWakeResponse, ToolStatus, codes, methods,
};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::{Mutex, broadcast};

pub const MAIN_SESSION: &str = "jeeves-main";

#[derive(Clone, Debug)]
pub struct TurnOutcome {
    pub session_id: String,
    pub reply: String,
    pub tools: Vec<String>,
    pub model: Option<String>,
    pub iterations: i32,
}

#[derive(Clone, Debug)]
pub struct ProgressNote {
    pub conversation: String,
    pub text: String,
}

pub fn explain(error: &RpcCallError) -> String {
    if error.code == codes::PROVIDER_ERROR {
        return format!(
            "the model side is not connected: {}\ncheck the key and the model name in `jeeves config` first.",
            error.message
        );
    }
    if error.code == codes::NOT_IMPLEMENTED {
        return format!("this is not built yet: {}", error.message);
    }
    if error.code == codes::INVALID_PARAMS {
        return format!(
            "the arguments are wrong, most likely the gateway and the app-server are different versions: {}",
            error.message
        );
    }
    format!(
        "Jeeves reported an error ({}): {}",
        error.code, error.message
    )
}

pub struct JeevesBridge {
    client: Arc<dyn RuntimeClient>,
    turn_lock: Mutex<()>,
    main_ready: Mutex<bool>,
}

impl JeevesBridge {
    pub fn new(client: Arc<dyn RuntimeClient>) -> Self {
        Self {
            client,
            turn_lock: Mutex::new(()),
            main_ready: Mutex::new(false),
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<ServerNotification> {
        self.client.subscribe()
    }

    async fn ensure_main_session(&self) -> std::result::Result<(), RpcCallError> {
        let mut ready = self.main_ready.lock().await;
        if *ready {
            return Ok(());
        }
        self.client
            .request(methods::SESSION_MAIN, json!({}))
            .await?;
        *ready = true;
        Ok(())
    }

    pub async fn ask(
        &self,
        conversation: &str,
        text: &str,
        source: Option<InteractionSource>,
        request_id: Option<&str>,
        origin_approval_source: Option<InteractionSource>,
        on_progress: Option<&(dyn Fn(ProgressNote) + Send + Sync)>,
    ) -> std::result::Result<TurnOutcome, RpcCallError> {
        let _turn_guard = self.turn_lock.lock().await;
        self.ensure_main_session().await?;

        let msg_id = request_id
            .map(str::to_string)
            .unwrap_or_else(|| format!("msg-{}", crate::channels::shared::pairing_code(12)));
        let mut rx = self.client.subscribe();
        let mut params = json!({
            "sessionId": MAIN_SESSION,
            "messageId": msg_id,
            "message": text,
            "channel": conversation,
        });
        if let Some(src) = &source {
            params["source"] = serde_json::to_value(src).unwrap_or(Value::Null);
        }
        if let Some(orig) = &origin_approval_source {
            params["originApprovalSource"] = serde_json::to_value(orig).unwrap_or(Value::Null);
        }
        if let Some(rid) = request_id {
            params["clientRequestId"] = json!(rid);
        }

        let res = self
            .client
            .request(methods::INTERACTION_START, params)
            .await?;
        let turn_id = res
            .get("turnId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        let mut reply = String::new();
        let mut tools = Vec::new();
        let mut model = None;
        let mut iterations = 0;

        loop {
            match rx.recv().await {
                Ok(note) => match note {
                    ServerNotification::TextDelta(d) if d.turn_id == turn_id => {
                        reply.push_str(&d.delta);
                    }
                    ServerNotification::ToolStarted(t) if t.turn_id == turn_id => {
                        tools.push(t.tool.clone());
                        if let Some(cb) = on_progress {
                            cb(ProgressNote {
                                conversation: conversation.to_string(),
                                text: format!("using {}…", t.tool),
                            });
                        }
                    }
                    ServerNotification::ToolCompleted(t) if t.turn_id == turn_id => {
                        if t.status == ToolStatus::Error
                            && let Some(cb) = on_progress
                        {
                            cb(ProgressNote {
                                conversation: conversation.to_string(),
                                text: format!(
                                    "{} did not succeed; it is trying another way",
                                    t.tool
                                ),
                            });
                        }
                    }
                    ServerNotification::TurnCompleted(c) if c.turn_id == turn_id => {
                        if !c.reply.is_empty() {
                            reply = c.reply;
                        }
                        model = c.meta.model;
                        iterations = c.iterations;
                        break;
                    }
                    _ => {}
                },
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }

        Ok(TurnOutcome {
            session_id: MAIN_SESSION.to_string(),
            reply,
            tools,
            model,
            iterations,
        })
    }

    pub async fn wake(&self, params: TaskWakeParams) -> Result<TaskWakeResponse> {
        let v = self
            .client
            .request(methods::TASK_WAKE, serde_json::to_value(params)?)
            .await?;
        Ok(serde_json::from_value(v)?)
    }

    pub async fn answer_approval_detailed(
        &self,
        turn_id: &str,
        request_id: &str,
        approved: bool,
        actor: &str,
        version: Option<i32>,
    ) -> Result<ApprovalAnswer> {
        let params = ApprovalRespondParams {
            turn_id: turn_id.to_string(),
            request_id: request_id.to_string(),
            approved,
            remember: jeeves_protocol::RememberScope::Once,
            version,
            actor: Some(actor.to_string()),
        };
        let v = self
            .client
            .request(methods::APPROVAL_RESPOND, serde_json::to_value(params)?)
            .await?;
        let resp: ApprovalRespondResponse = serde_json::from_value(v)?;
        Ok(ApprovalAnswer {
            accepted: resp.accepted,
            answered_by: resp.answered_by,
        })
    }

    pub async fn locate_approval(
        &self,
        turn_id: &str,
        request_id: &str,
    ) -> Result<Option<ApprovalOrigin>> {
        let v = self
            .client
            .request(
                methods::APPROVAL_PENDING,
                json!({ "sessionId": MAIN_SESSION }),
            )
            .await?;
        let resp: ApprovalPendingResponse = serde_json::from_value(v)?;
        let Some(entry) = resp
            .approvals
            .into_iter()
            .find(|a| a.request.turn_id == turn_id && a.request.request_id == request_id)
        else {
            return Ok(None);
        };
        let source = entry.task.as_ref().and_then(|t| t.source.clone());
        Ok(Some(ApprovalOrigin {
            source,
            task: entry.task,
            bind_to_sender: false,
        }))
    }

    pub async fn claim_notice(&self, account_id: &str) -> Result<Option<ChannelNotice>> {
        let params = ChannelNoticeClaim {
            account_id: account_id.to_string(),
        };
        let v = self
            .client
            .request(methods::CHANNEL_NOTICE_CLAIM, serde_json::to_value(params)?)
            .await?;
        let resp: ChannelNoticeResponse = serde_json::from_value(v)?;
        Ok(resp.notice)
    }

    pub async fn ack_notice(&self, account_id: &str, id: &str, remote_id: &str) -> Result<()> {
        let params = ChannelNoticeAck {
            account_id: account_id.to_string(),
            id: id.to_string(),
            remote_id: remote_id.to_string(),
        };
        let _ = self
            .client
            .request(methods::CHANNEL_NOTICE_ACK, serde_json::to_value(params)?)
            .await?;
        Ok(())
    }

    pub fn spawn_notification_forwarder<F>(&self, mut on_task: F)
    where
        F: FnMut(TaskUpdatedNotification) + Send + 'static,
    {
        let mut rx = self.client.subscribe();
        tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(ServerNotification::TaskUpdated(u)) => on_task(u),
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        });
    }

    pub fn spawn_approval_forwarder<F>(&self, mut on_req: F)
    where
        F: FnMut(ApprovalRequestedNotification) + Send + 'static,
    {
        let mut rx = self.client.subscribe();
        tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(ServerNotification::ApprovalRequested(r)) => on_req(r),
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        });
    }
}
