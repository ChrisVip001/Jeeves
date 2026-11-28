//! Error finalization preserves human controls and commits exact terminal identities together.
use crate::{EventSink, Server};
use anyhow::Context;
use jeeves_state::{RunStatus, TaskStatus};

async fn checkpoint(server: &Server, turn_id: &str, status: &str) {
    if let Err(error) = server.checkpoints.finish(turn_id, status).await {
        eprintln!("(jeeves) failed turn checkpoint could not be closed: {error}");
    }
}
async fn close_run(server: &Server, id: Option<&str>, status: RunStatus, reason: &str) {
    if let Some(id) = id {
        if let Err(error) = server.runs.close(id, status, Some(reason)).await {
            eprintln!("(jeeves) failed run could not be closed: {error}");
            return;
        }
        let recorded = async {
            let run = server.runs.get(id).await?.context("closed run not found")?;
            server
                .events
                .append(
                    &run.task_id,
                    Some(id),
                    "run_finished",
                    Some(status.as_str()),
                )
                .await?;
            Ok::<(), anyhow::Error>(())
        }
        .await;
        if let Err(error) = recorded {
            eprintln!("(jeeves) failed run finish event could not be recorded: {error}");
        }
    }
}

pub(crate) async fn finish(
    server: &Server,
    sink: &EventSink,
    turn_id: &str,
    run_id: Option<&str>,
    task_id: Option<&str>,
    message: &str,
) {
    let Some(task_id) = task_id else {
        checkpoint(server, turn_id, "abandoned").await;
        close_run(server, run_id, RunStatus::Failed, message).await;
        return;
    };
    let control = server.session_write_lock(&format!("task-control:{task_id}"));
    let _control = control.lock().await;
    let task = match server.tasks.get(task_id).await {
        Ok(Some(task)) => task,
        outcome => {
            eprintln!(
                "(jeeves) task state unavailable during failure; retained for review: {outcome:?}"
            );
            checkpoint(server, turn_id, "suspended").await;
            close_run(server, run_id, RunStatus::Waiting, message).await;
            return;
        }
    };
    if task
        .current_turn_id
        .as_deref()
        .is_some_and(|current| current != turn_id)
    {
        eprintln!("(jeeves) stale turn failure retained without changing the newer task execution");
        checkpoint(server, turn_id, "abandoned").await;
        close_run(server, run_id, RunStatus::Failed, message).await;
        return;
    }
    let charged = async {
        if let Some(run) = run_id {
            server
                .usage
                .charge_pending(None, Some(run))
                .await
                .map_err(|e| e.to_string())?;
        }
        if let Some(row) = server
            .checkpoints
            .get(turn_id)
            .await
            .map_err(|e| e.to_string())?
        {
            if row.run_id.as_deref() != run_id {
                return Err("Failed checkpoint belongs to a different execution".to_string());
            }
            let usage = crate::task::contract::checkpoint_usage(&row.usage_json)?;
            crate::task::contract::charge_checkpoint(server, &row, usage).await?;
        }
        Ok::<(), String>(())
    }
    .await;
    let charged = match charged {
        Ok(()) => server
            .usage
            .check_task_budget_evidence(task_id)
            .await
            .map_err(|e| e.to_string()),
        Err(error) => Err(format!(
            "Known checkpoint usage could not be charged: {error}"
        )),
    };
    let accounting_failed = charged.is_err();
    let reason = match charged {
        Ok(()) => message.to_string(),
        Err(error) => {
            let reason = format!("{message}; task accounting requires review: {error}");
            eprintln!("(jeeves) {reason}");
            reason
        }
    };
    let message = reason.as_str();
    let preserved = match task.status {
        TaskStatus::Cancelled => Some((RunStatus::Cancelled, "abandoned")),
        TaskStatus::Done => Some((RunStatus::Completed, "done")),
        TaskStatus::Failed => Some((RunStatus::Failed, "abandoned")),
        TaskStatus::Suspended => Some((RunStatus::Suspended, "suspended")),
        TaskStatus::NeedsAttention => Some((RunStatus::Waiting, "suspended")),
        _ => None,
    };
    if let Some((status, boundary)) = preserved {
        checkpoint(server, turn_id, boundary).await;
        close_run(
            server,
            run_id,
            status,
            task.last_stop_reason
                .as_deref()
                .unwrap_or("Preserved existing task stop"),
        )
        .await;
        crate::task::notify(sink, &task, task.last_stop_reason.as_deref());
        return;
    }
    if accounting_failed {
        if let Err(error) = server.checkpoints.review(turn_id, run_id, message).await {
            eprintln!("(jeeves) failed accounting review could not be committed: {error}");
        }
    } else {
        checkpoint(server, turn_id, "abandoned").await;
        if let Err(error) = crate::completion_delivery::finish_task(
            server,
            task_id,
            TaskStatus::Failed,
            Some(message),
            None,
            turn_id,
            run_id,
        )
        .await
        {
            eprintln!(
                "(jeeves) turn failure could not be committed: {}",
                error.message
            );
        }
    }
    if let Ok(Some(task)) = server.tasks.get(task_id).await {
        crate::task::notify(sink, &task, Some(message));
    }
}
