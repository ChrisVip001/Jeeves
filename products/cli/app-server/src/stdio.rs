//! Assemble the personal Runtime's stdio service, frame newline-delimited JSON-RPC,
//! and drain host workers at shutdown.
//!
//! Newline-delimited JSON was chosen over Content-Length framing because it can be hand-debugged with
//! `echo '…' | jeeves app-server`, and connected from any language in three lines of code
//! (write a line, read a line). The complexity of LSP/MCP-style framing buys nothing comparable
//! at this scale.
//!
//! **stdout has exactly one writer.** The request loop pushes notifications and responses into the
//! channel, and the writer persists them in order, flushing frame by frame — so the streamed
//! `textDelta`s arrive at the browser one by one, without interleaving with responses or corrupting lines.

use crate::{Server, handle};
use anyhow::Result;
use jeeves_protocol::{
    ErrorObject, JSONRPC_VERSION, JsonRpcError, JsonRpcMessage, JsonRpcRequest, codes,
};
use jeeves_runtime::events::{EventSink, Frame};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

pub async fn run_stdio(server: Server) -> Result<()> {
    let service = Stdio::open();
    {
        let server = server.clone();
        let sink = service.sink();
        tokio::spawn(async move {
            if server
                .settings()
                .behavior
                .as_ref()
                .is_none_or(|b| b.recovery)
            {
                crate::resume::reconcile(&server, &sink).await;
                crate::task::dispatch::kick(server, Box::new(sink));
            }
        });
    }

    let renewal = tokio::spawn(crate::mcp_renewal::run(server.clone()));
    let (stop_recurring, drain) = tokio::sync::watch::channel(false);
    let (weekly_host, weekly_sink) = (server.clone(), service.sink());
    let weekly = server.host.extension.responsibility_worker(
        Box::new(weekly_host),
        Box::new(weekly_sink),
        drain,
    );
    let read = service
        .serve(|request, sink| {
            let server = server.clone();
            async move { handle(&server, request, sink).await }
        })
        .await;
    renewal.abort();
    let _ = renewal.await;
    stop_recurring.send_replace(true);
    let mut weekly = weekly;
    if tokio::time::timeout(std::time::Duration::from_secs(12), &mut weekly)
        .await
        .is_err()
    {
        eprintln!("(jeeves) responsibility drain elapsed; interrupted work will require review");
        weekly.abort();
        let _ = weekly.await;
    }
    service.close().await;
    server.stop_memory_worker().await;
    server.host.mcp.close().await;
    read
}

struct Stdio {
    tx: mpsc::UnboundedSender<Frame>,
    writer: tokio::task::JoinHandle<()>,
}

impl Stdio {
    fn open() -> Self {
        let (tx, mut rx) = mpsc::unbounded_channel::<Frame>();

        let writer = tokio::spawn(async move {
            let mut stdout = tokio::io::stdout();
            while let Some(frame) = rx.recv().await {
                let text = match frame {
                    Frame::Notification(notification) => notification_line(&notification),
                    Frame::Response(response) => {
                        serde_json::to_string(&response).expect("serialize")
                    }
                };
                if stdout.write_all(text.as_bytes()).await.is_err()
                    || stdout.write_all(b"\n").await.is_err()
                    || stdout.flush().await.is_err()
                {
                    break;
                }
            }
        });

        Self { tx, writer }
    }

    fn sink(&self) -> EventSink {
        EventSink::new(self.tx.clone())
    }

    async fn serve<F>(&self, handle: impl Fn(JsonRpcRequest, EventSink) -> F) -> Result<()>
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        let mut lines = BufReader::new(tokio::io::stdin()).lines();
        while let Some(line) = lines.next_line().await? {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }

            let sink = self.sink();
            match serde_json::from_str::<JsonRpcRequest>(line) {
                Ok(request) => {
                    if runs_concurrently(&request.method) {
                        tokio::spawn(handle(request, sink));
                    } else {
                        handle(request, sink).await;
                    }
                }
                Err(e) => sink.response(JsonRpcMessage::Error(JsonRpcError {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: None,
                    error: ErrorObject::new(codes::PARSE_ERROR, format!("parse failed: {e}")),
                })),
            }
        }

        Ok(())
    }

    async fn close(self) {
        drop(self.tx);
        let _ = self.writer.await;
    }
}

/// Methods spawned instead of awaited in the read loop.
///
/// Turns: `interaction/start` runs a turn just like `turn/start` (and holds its own
/// per-session lock); awaiting it inline blocked the `approval/respond` a chat gateway sends
/// while the turn waits. Reads: every open tab polls these, and queued behind one slow write
/// they stall the whole dashboard. Writes stay in arrival order.
fn runs_concurrently(method: &str) -> bool {
    use jeeves_protocol::methods::*;
    method == TURN_START
        || method == INTERACTION_START
        || READS.contains(&method)
        || matches!(
            method,
            BROWSER_INPUT
                | BROWSER_DOWNLOAD
                | BROWSER_DOWNLOADS
                | BROWSER_START
                | BROWSER_FRAME
                | BROWSER_CONTROL
                | DESKTOP_SELECT
                | DESKTOP_OBSERVE
                | DESKTOP_ACT
                | DESKTOP_TAKEOVER
                | DESKTOP_MODEL
                | DESKTOP_FRAME
                | DESKTOP_SHARE
        )
}

/// One `turn/notification` frame, serialized in a single pass. Going through
/// `serde_json::Value` first built the whole payload as a tree and then walked it again.
fn notification_line(notification: &jeeves_protocol::ServerNotification) -> String {
    let params = serde_json::to_string(notification).expect("serialize");
    format!(r#"{{"jsonrpc":"{JSONRPC_VERSION}","method":"turn/notification","params":{params}}}"#)
}

/// Handlers that only read state; their order relative to other requests carries no meaning.
const READS: &[&str] = &[
    jeeves_protocol::methods::CONFIG_READ,
    jeeves_protocol::methods::MODEL_PROFILES,
    jeeves_protocol::methods::MODEL_ROUTES,
    jeeves_protocol::methods::MODEL_LIST,
    jeeves_protocol::methods::USAGE_SUMMARY,
    jeeves_protocol::methods::SESSION_LIST,
    jeeves_protocol::methods::SESSION_GET,
    jeeves_protocol::methods::SESSION_MESSAGES,
    jeeves_protocol::methods::SESSION_PERMISSION_GET,
    jeeves_protocol::methods::TURN_LIST,
    jeeves_protocol::methods::TURN_OPERATIONS,
    jeeves_protocol::methods::TASK_LIST,
    jeeves_protocol::methods::TASK_VIEW,
    jeeves_protocol::methods::TASK_EVENTS,
    jeeves_protocol::methods::TASK_RUNS,
    jeeves_protocol::methods::TASK_OPERATIONS,
    jeeves_protocol::methods::TASK_ARTIFACTS,
    jeeves_protocol::methods::TASK_GIT_CHECKPOINT_POLICY,
    jeeves_protocol::methods::TODO_VIEW,
    jeeves_protocol::methods::APPROVAL_PENDING,
    jeeves_protocol::methods::APPROVAL_LOG,
    jeeves_protocol::methods::MEMORY_LIST,
    jeeves_protocol::methods::MEMORY_LIST_EPISODES,
    jeeves_protocol::methods::SCHEDULE_LIST,
    jeeves_protocol::methods::DEVICE_LIST,
    jeeves_protocol::methods::BROWSER_LIST,
];

#[cfg(test)]
mod tests {
    use super::{notification_line, runs_concurrently};
    use jeeves_protocol::methods;

    #[test]
    fn turns_are_spawned_so_approvals_can_still_get_in() {
        assert!(runs_concurrently(methods::TURN_START));
        assert!(runs_concurrently(methods::INTERACTION_START));
        for method in [
            methods::DESKTOP_SELECT,
            methods::DESKTOP_ACT,
            methods::DESKTOP_SHARE,
        ] {
            assert!(runs_concurrently(method));
        }
        assert!(!runs_concurrently(methods::APPROVAL_RESPOND));
        assert!(!runs_concurrently(methods::MEMORY_REMEMBER));
    }

    #[test]
    fn a_notification_line_matches_the_envelope_it_replaced() {
        let notification = jeeves_protocol::ServerNotification::TextDelta(
            jeeves_protocol::TextDeltaNotification {
                turn_id: "t-1".into(),
                delta: "片段 \"quoted\"".into(),
            },
        );
        let old = serde_json::to_string(&jeeves_protocol::JsonRpcNotification {
            jsonrpc: jeeves_protocol::JSONRPC_VERSION.to_string(),
            method: "turn/notification".to_string(),
            params: Some(serde_json::to_value(&notification).unwrap()),
        })
        .unwrap();
        let new = notification_line(&notification);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&new).unwrap(),
            serde_json::from_str::<serde_json::Value>(&old).unwrap()
        );
    }

    #[test]
    fn polled_reads_do_not_queue_behind_writes_and_writes_keep_their_order() {
        for method in [
            methods::SESSION_LIST,
            methods::TASK_LIST,
            methods::TASK_EVENTS,
            methods::APPROVAL_PENDING,
            methods::CONFIG_READ,
        ] {
            assert!(runs_concurrently(method), "{method}");
        }
        for method in [
            methods::CONFIG_WRITE,
            methods::MODEL_SAVE,
            methods::SCHEDULE_SAVE,
            methods::TASK_CREATE,
            methods::SESSION_UPDATE,
        ] {
            assert!(!runs_concurrently(method), "{method}");
        }
    }
}
