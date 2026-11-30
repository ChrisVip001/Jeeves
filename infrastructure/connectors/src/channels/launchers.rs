//! High-level gateway runners for Lark and Telegram (used in-process by `jeeves-ops` or by `jeeves gateway`).
use crate::channels::approvals::{ApprovalOrigin, ApprovalRelay, BoxFuture, RelayDeps};
use crate::channels::bridge::JeevesBridge;
use crate::channels::lark::{LarkAdapter, LarkOptions};
use crate::channels::lark_inbox::LarkInbox;
use crate::channels::reports::{ChannelNotice, ReportDeps, TaskReporter};
use crate::channels::runtime_client::{HttpRuntimeClient, RuntimeClient, StdioRuntimeClient};
use crate::channels::telegram::{TelegramAdapter, TelegramOptions};
use anyhow::Result;
use jeeves_protocol::{ApprovalRequestedNotification, InteractionSource};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::watch;

struct BridgeReportDeps {
    account_id: String,
    bridge: Arc<JeevesBridge>,
    adapter: Arc<LarkAdapter>,
    on_log: Arc<dyn Fn(&str) + Send + Sync>,
}

impl ReportDeps for BridgeReportDeps {
    fn claim(&self) -> BoxFuture<'_, Result<Option<ChannelNotice>>> {
        Box::pin(self.bridge.claim_notice(&self.account_id))
    }

    fn send<'a>(&'a self, notice: &'a ChannelNotice) -> BoxFuture<'a, Result<String>> {
        Box::pin(
            self.adapter
                .report(&notice.chat_id, &notice.message_id, &notice.text),
        )
    }

    fn ack<'a>(&'a self, id: &'a str, remote_id: &'a str) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.bridge.ack_notice(&self.account_id, id, remote_id))
    }

    fn on_log(&self, text: &str) {
        (self.on_log)(text);
    }
}

struct BridgeRelayDeps {
    bridge: Arc<JeevesBridge>,
    adapter: Arc<LarkAdapter>,
    on_log: Arc<dyn Fn(&str) + Send + Sync>,
}

impl RelayDeps for BridgeRelayDeps {
    fn locate<'a>(
        &'a self,
        turn_id: &'a str,
        request_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<ApprovalOrigin>>> {
        Box::pin(self.bridge.locate_approval(turn_id, request_id))
    }

    fn send_card<'a>(
        &'a self,
        chat_id: &'a str,
        message_id: &'a str,
        card: Value,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move { self.adapter.send_card(chat_id, message_id, &card).await })
    }

    fn send_origin_approval<'a>(
        &'a self,
        source: &'a InteractionSource,
        request: &'a ApprovalRequestedNotification,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.adapter.request_origin_approval(source, request).await;
            Ok(())
        })
    }

    fn on_log(&self, text: &str) {
        (self.on_log)(text);
    }
}

pub async fn connect_runtime(
    runtime_url: Option<String>,
    token: Option<String>,
    jeeves_bin: Option<String>,
    cwd: Option<PathBuf>,
    extra_env: Vec<(String, String)>,
) -> Result<Arc<dyn RuntimeClient>> {
    if let Some(url) = runtime_url {
        return Ok(HttpRuntimeClient::new(url, token));
    }
    let bin = jeeves_bin.unwrap_or_else(|| "jeeves".to_string());
    let client =
        StdioRuntimeClient::spawn(&bin, &["app-server".to_string()], cwd.as_ref(), &extra_env)
            .await?;
    Ok(client)
}

pub async fn run_lark(
    options: LarkOptions,
    home: PathBuf,
    runtime: Arc<dyn RuntimeClient>,
    mut stop_rx: watch::Receiver<bool>,
    on_log: Arc<dyn Fn(&str) + Send + Sync>,
) -> Result<()> {
    let inbox = LarkInbox::for_account(&home, &options.app_id).await?;
    let bridge = Arc::new(JeevesBridge::new(runtime));
    let adapter = LarkAdapter::new(
        options.clone(),
        inbox,
        Arc::clone(&bridge),
        Arc::clone(&on_log),
    );

    let reporter = TaskReporter::new(Arc::new(BridgeReportDeps {
        account_id: options.app_id.clone(),
        bridge: Arc::clone(&bridge),
        adapter: Arc::clone(&adapter),
        on_log: Arc::clone(&on_log),
    }));
    let reporter_boot = reporter.clone();
    tokio::spawn(async move {
        reporter_boot.drain().await;
    });
    let reporter_updates = reporter.clone();
    bridge.spawn_notification_forwarder(move |_| {
        let r = reporter_updates.clone();
        tokio::spawn(async move {
            r.drain().await;
        });
    });

    let relay = ApprovalRelay::new(Arc::new(BridgeRelayDeps {
        bridge: Arc::clone(&bridge),
        adapter: Arc::clone(&adapter),
        on_log: Arc::clone(&on_log),
    }));
    bridge.spawn_approval_forwarder(move |req| {
        relay.notify(req);
    });

    let runner = Arc::clone(&adapter);
    let stop_listener = tokio::spawn(async move {
        let _ = stop_rx.changed().await;
        if *stop_rx.borrow() {
            runner.stop();
        }
    });

    adapter.run().await;
    stop_listener.abort();
    Ok(())
}

pub async fn run_telegram(
    options: TelegramOptions,
    runtime: Arc<dyn RuntimeClient>,
    mut stop_rx: watch::Receiver<bool>,
) -> Result<()> {
    let allow = options.allow.clone();
    let bridge = Arc::new(JeevesBridge::new(runtime));
    let adapter = Arc::new(TelegramAdapter::new(options, Arc::clone(&bridge)));

    let adapter_req = Arc::clone(&adapter);
    bridge.spawn_approval_forwarder(move |req| {
        let a = Arc::clone(&adapter_req);
        let chats = allow.clone();
        tokio::spawn(async move {
            for chat_id in chats {
                if let Err(error) = a.send_approval(&chat_id, &req).await {
                    eprintln!("[telegram] could not ask {chat_id} for approval: {error}");
                }
            }
        });
    });

    let runner = Arc::clone(&adapter);
    let stop_listener = tokio::spawn(async move {
        let _ = stop_rx.changed().await;
        if *stop_rx.borrow() {
            runner.stop();
        }
    });

    adapter.run().await;
    stop_listener.abort();
    Ok(())
}
