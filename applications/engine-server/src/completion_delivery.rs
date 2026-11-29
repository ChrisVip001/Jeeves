//! Dispatch only completion receipts committed with their task status.
use crate::Server;
use jeeves_state::completions::Completions;
use jeeves_tools::notify::{Notifier, NotifyEvent};
use std::sync::Arc;

pub(crate) fn approval_decisions(
    rows: Option<Vec<jeeves_state::completions::ReceiptApproval>>,
) -> Option<Vec<jeeves_protocol::ReceiptApproval>> {
    rows.map(|rows| {
        rows.into_iter()
            .map(|row| jeeves_protocol::ReceiptApproval {
                request_id: row.request_id,
                tool: row.tool,
                outcome: row.outcome,
            })
            .collect()
    })
}

pub(crate) fn start(
    rows: &Arc<Completions>,
    notifier: Option<&Arc<dyn Notifier>>,
    lock: &Arc<tokio::sync::Mutex<()>>,
    home: std::path::PathBuf,
) {
    let (rows, notifier, lock) = (
        Arc::downgrade(rows),
        notifier.map(Arc::downgrade),
        Arc::downgrade(lock),
    );
    tokio::spawn(async move {
        loop {
            {
                let (Some(rows), Some(lock)) = (rows.upgrade(), lock.upgrade()) else {
                    return;
                };
                let _guard = lock.lock().await;
                crate::schedule_output::deliver(&rows.schedules(), &home).await;
                if let Some(notifier) = notifier.as_ref().and_then(|notifier| notifier.upgrade()) {
                    deliver(&rows, notifier.as_ref()).await;
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        }
    });
}

pub(crate) async fn flush(server: &Server) {
    let _guard = server.engine.completion_lock.lock().await;
    crate::schedule_output::deliver(
        &server.engine.completions.schedules(),
        &server.settings().home,
    )
    .await;
    if let Some(notifier) = &server.host.notifier {
        deliver(&server.engine.completions, notifier.as_ref()).await;
    }
}

pub(crate) async fn deliver(rows: &Completions, notifier: &dyn Notifier) {
    let pending = match rows.pending().await {
        Ok(rows) => rows,
        Err(error) => {
            eprintln!("(jeeves) task completion outbox unavailable: {error}");
            return;
        }
    };
    let target = notifier.delivery_target();
    for row in pending {
        if row.notify_target != target {
            eprintln!(
                "(jeeves) task {} completion retained: notification destination changed",
                row.task_id
            );
            continue;
        }
        let event = if row.is_goal {
            NotifyEvent::GoalFinished {
                session_id: row.session_id.unwrap_or_default(),
                status: match row.status.as_str() {
                    "done" => "satisfied",
                    "needs_attention" => "blocked",
                    other => other,
                }
                .into(),
                reason: row.reason,
            }
        } else {
            NotifyEvent::TaskFinished {
                id: row.task_id.clone(),
                title: row.title,
                status: row.status,
                reason: row.reason,
            }
        };
        match notifier.enqueue_once(&format!("task:{}:{}", row.task_id, row.id), event) {
            Ok(()) => {
                if let Err(error) = rows.enqueued(row.id).await {
                    eprintln!(
                        "(jeeves) completion {} enqueue receipt could not be recorded: {error}",
                        row.id
                    );
                }
            }
            Err(error) => eprintln!(
                "(jeeves) task {} completion retained for retry: {error}",
                row.task_id
            ),
        }
    }
    let schedules = rows.schedules();
    match schedules.pending().await {
        Err(error) => eprintln!("(jeeves) schedule completion outbox unavailable: {error}"),
        Ok(pending) => {
            for row in pending {
                if row.notify_target != target {
                    eprintln!(
                        "(jeeves) schedule '{}' completion retained: notification destination changed",
                        row.name
                    );
                    continue;
                }
                let preview = if row.preview.is_empty() {
                    row.detail.chars().take(120).collect()
                } else {
                    row.preview
                };
                let event = NotifyEvent::ScheduleRan {
                    name: row.name.clone(),
                    status: row.status,
                    preview,
                };
                if row.engine_owned {
                    let delivery = async {
                        if schedules
                            .reserve_notice(&row.name, &row.minute, target.as_deref())
                            .await?
                        {
                            let receipt = notifier.send_once(event.message()).await;
                            schedules
                                .record_notice(
                                    &row.name,
                                    &row.minute,
                                    receipt.as_ref().err().map(String::as_str),
                                )
                                .await?;
                            receipt.map_err(anyhow::Error::msg)?;
                        }
                        anyhow::Ok(())
                    }
                    .await;
                    if let Err(error) = delivery {
                        eprintln!(
                            "(jeeves) schedule '{}' notification requires review: {error}",
                            row.name
                        );
                    }
                    continue;
                }
                match notifier.enqueue_once(&format!("schedule:{}:{}", row.name, row.minute), event)
                {
                    Ok(()) => {
                        if let Err(error) = schedules.enqueued(&row.name, &row.minute).await {
                            eprintln!(
                                "(jeeves) schedule completion enqueue receipt not recorded: {error}"
                            );
                        }
                    }
                    Err(error) => eprintln!(
                        "(jeeves) schedule '{}' completion retained for retry: {error}",
                        row.name
                    ),
                }
            }
        }
    }
}
