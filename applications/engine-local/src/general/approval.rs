//! The local owner reviews exact arguments and a nonce before the adapter receives permission.
use jeeves_infra::tools::approval::{
    ApprovalBroker, ApprovalFut, ApprovalOutcome, ApprovalRequest,
};
use jeeves_state::{Approvals, approvals::Decision};
use serde::Deserialize;
use serde_json::json;
use std::{
    io::{BufRead, Write},
    sync::Arc,
};
use tokio::sync::{Mutex, mpsc};

pub struct Console {
    turn: String,
    pool: sqlx::SqlitePool,
    input: Arc<Mutex<mpsc::Receiver<Answer>>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Answer {
    request_id: String,
    approved: bool,
}

impl Console {
    pub fn new(turn: &str, pool: &sqlx::SqlitePool) -> Self {
        let (tx, rx) = mpsc::channel(1);
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                let Ok(answer) = serde_json::from_str(&line) else {
                    break;
                };
                if tx.blocking_send(answer).is_err() {
                    break;
                }
            }
        });
        Self {
            turn: turn.into(),
            pool: pool.clone(),
            input: Arc::new(Mutex::new(rx)),
        }
    }

    async fn decide(
        pool: sqlx::SqlitePool,
        turn: String,
        input: Arc<Mutex<mpsc::Receiver<Answer>>>,
        request: ApprovalRequest,
    ) -> anyhow::Result<ApprovalOutcome> {
        let mut reader = input.lock().await;
        let id: String = sqlx::query_scalar("SELECT lower(hex(randomblob(16)))")
            .fetch_one(&pool)
            .await?;
        let timeout = std::time::Duration::from_secs(request.timeout_secs.try_into()?);
        println!(
            "{}",
            json!({"event":"approval","requestId":id,"turn":turn,"tool":request.tool,
                    "preview":request.args_preview,"reason":request.reason,"timeoutSeconds":request.timeout_secs})
        );
        std::io::stdout().flush()?;
        let (outcome, label) = match tokio::time::timeout(timeout, reader.recv()).await {
            Ok(Some(answer)) if answer.request_id == id && answer.approved => {
                (ApprovalOutcome::Approved, "approved")
            }
            Ok(Some(answer)) if answer.request_id == id => (ApprovalOutcome::Denied, "denied"),
            Err(_) => (ApprovalOutcome::TimedOut, "timeout"),
            _ => (ApprovalOutcome::Withdrawn, "voided"),
        };
        Approvals::new(pool)
            .log(&Decision {
                turn_id: &turn,
                request_id: &id,
                tool: &request.tool,
                args_preview: &request.args_preview,
                reason: &request.reason,
                outcome: label,
                actor: "local-owner",
            })
            .await?;
        Ok(outcome)
    }
}

impl ApprovalBroker for Console {
    fn request(&self, request: ApprovalRequest) -> ApprovalFut {
        let decision = Self::decide(
            self.pool.clone(),
            self.turn.clone(),
            self.input.clone(),
            request,
        );
        Box::pin(async move {
            decision.await.unwrap_or_else(|error| {
                eprintln!("Approval unavailable: {error}");
                ApprovalOutcome::Withdrawn
            })
        })
    }
}
