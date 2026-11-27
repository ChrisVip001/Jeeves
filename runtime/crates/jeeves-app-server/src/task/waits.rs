//! Wait only for jobs belonging to a task already authorized by a human.
use crate::{EventSink, Server};
use jeeves_provider::Message;
use jeeves_state::waits::{JOB_WAIT_REASON, JobWait, JobWaits};

pub(crate) fn arm(server: Server, sink: EventSink, wait: JobWait) {
    tokio::spawn(async move {
        let waits = JobWaits::new(server.pool.clone());
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            let current = match waits.get(&wait.task_id).await {
                Ok(Some(row))
                    if row.state == "waiting"
                        && row.run_id == wait.run_id
                        && row.turn_id == wait.turn_id =>
                {
                    row
                }
                Ok(_) => return,
                Err(e) => {
                    eprintln!("(jeeves) task wait unavailable: {e}");
                    continue;
                }
            };
            let task = match server.tasks.get(&wait.task_id).await {
                Ok(Some(task)) => task,
                Ok(None) => return,
                Err(e) => {
                    eprintln!("(jeeves) waiting task unavailable: {e}");
                    continue;
                }
            };
            if task.status != jeeves_state::TaskStatus::Suspended
                || task.suspend_reason.as_deref() != Some(JOB_WAIT_REASON)
            {
                if let Err(e) = waits.cancel_obsolete(&wait).await {
                    eprintln!("(jeeves) obsolete task wait could not be cleared: {e}");
                    continue;
                }
                return;
            }
            let jobs = match waits.jobs(&wait.task_id).await {
                Ok(jobs) => jobs,
                Err(e) => {
                    eprintln!("(jeeves) waiting job states unavailable: {e}");
                    continue;
                }
            };
            if jobs.iter().any(|job| job.status == "running") {
                continue;
            }
            let coding_failure = crate::task::worktree::owned(&server.settings().home, Some(&task))
                .is_some()
                && jobs.iter().any(|job| job.status == "failed");
            if coding_failure
                || jobs.is_empty()
                || jobs
                    .iter()
                    .any(|job| matches!(job.status.as_str(), "interrupted" | "killed"))
            {
                let reason = if coding_failure {
                    "The coding executor failed; review the worktree and job log before continuing"
                } else {
                    "A background job was interrupted or stopped; reconcile before continuing"
                };
                let lock = server.session_write_lock(&format!("task-control:{}", wait.task_id));
                let _guard = lock.lock().await;
                if review(&server, &sink, &wait, reason).await {
                    return;
                }
                continue;
            }
            if server.resolved().is_none()
                || !server.active_turns(Some(&wait.session_id)).is_empty()
            {
                continue;
            }
            if resume_waiting(&server, &sink, current, &jobs).await {
                return;
            }
        }
    });
}

/// A damaged or interrupted job wait stops its own attempt durably before notifying the owner.
pub(crate) async fn review(
    server: &Server,
    sink: &EventSink,
    wait: &JobWait,
    reason: &str,
) -> bool {
    if let Err(e) = server
        .checkpoints
        .review(&wait.turn_id, Some(&wait.run_id), reason)
        .await
    {
        eprintln!(
            "(jeeves) could not record review of job wait {}: {e}",
            wait.task_id
        );
        return false;
    }
    eprintln!("(jeeves) job wait {} stopped: {reason}", wait.task_id);
    if let Ok(Some(task)) = server.tasks.get(&wait.task_id).await
        && task.last_stop_reason.as_deref() == Some(reason)
    {
        crate::task::notify(sink, &task, Some(reason));
    }
    true
}

pub(crate) async fn resume_waiting(
    server: &Server,
    sink: &EventSink,
    wait: JobWait,
    jobs: &[jeeves_state::JobRow],
) -> bool {
    let mut row = match server.checkpoints.get(&wait.turn_id).await {
        Ok(Some(row)) if row.status == "waiting_jobs" => row,
        Ok(_) => return false,
        Err(e) => {
            eprintln!("(jeeves) waiting checkpoint unavailable: {e}");
            return false;
        }
    };
    let messages = serde_json::from_str::<Vec<Message>>(&row.messages_json)
        .map_err(|_| "Waiting checkpoint has unreadable working memory".to_string())
        .and_then(|messages| {
            crate::task::recovery::require_known_messages(&messages)
                .map_err(|e| e.message)
                .map(|_| messages)
        });
    let mut messages = match messages {
        Ok(messages) => messages,
        Err(reason) => return review(server, sink, &wait, &reason).await,
    };
    let summary = jobs
        .iter()
        .map(|job| {
            format!(
                "{}: {}, exit {:?}; output {}",
                job.id,
                job.status,
                job.exit_code,
                job.log_path.as_deref().unwrap_or("unavailable")
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    messages.push(Message::user_text(format!("The background jobs for this authorized task have finished. Review the actual output and verify the task before claiming completion. Do not relaunch a completed command merely because this turn resumed.\n{summary}")));
    row.messages_json = match serde_json::to_string(&messages) {
        Ok(json) => json,
        Err(_) => return false,
    };
    crate::resume::resume_turn(server, sink, row, Some(crate::wake::Wake::Jobs(wait))).await
}
