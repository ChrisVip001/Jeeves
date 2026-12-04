//! Poll a durable task wait using only host-owned capabilities.
use crate::{
    events::EventOutlet,
    task_workers::TaskWorkerHost,
    task_worktree,
    waits::{Poll, Wake},
};
use anyhow::{Context, Result};
use jeeves_protocol::{ServerNotification, TaskUpdatedNotification};
use jeeves_state::external_waits::{ExternalWaits, INPUT_WAIT_REASON, InputCondition};

pub fn arm(host: Box<dyn TaskWorkerHost>, sink: Box<dyn EventOutlet>, wait: Wake) {
    tokio::spawn(async move {
        let mut next_poll = tokio::time::Instant::now();
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            let task = match host.tasks().get(wait.task_id()).await {
                Ok(Some(task)) => task,
                Ok(None) => return,
                Err(error) => {
                    eprintln!("(jeeves) wait task unavailable: {error}");
                    continue;
                }
            };
            let coding = task_worktree::owned(&host.home(), Some(&task)).is_some();
            match wait.poll(host.pool(), coding).await {
                Ok(Poll::Inactive) => return,
                Ok(Poll::Reviewed(reason)) => {
                    if let Ok(Some(current)) = host.tasks().get(wait.task_id()).await {
                        sink.notification(ServerNotification::TaskUpdated(
                            TaskUpdatedNotification {
                                task_id: current.id.clone(),
                                session_id: current.session_id.clone(),
                                status: current.status.as_str().to_string(),
                                rounds_used: current.rounds_used,
                                reason: Some(reason.clone()),
                            },
                        ));
                    }
                    return;
                }
                Ok(Poll::Ready(cp))
                    if host.has_model() && host.active_turn_ids(wait.session_id()).is_empty() =>
                {
                    if host.resume_checkpoint(cp, Some(wait.clone())).await {
                        return;
                    }
                }
                Ok(Poll::AwaitInput(input)) if tokio::time::Instant::now() >= next_poll => {
                    if let Some(observed) = host.observe_input(&input).await {
                        next_poll = tokio::time::Instant::now() + std::time::Duration::from_mins(1);
                        if signal(&*host, &input, observed).await.is_err() {
                            eprintln!(
                                "(jeeves) connector poll failed for {}; wait retained",
                                wait.task_id()
                            );
                        }
                    }
                }
                Ok(_) => (),
                Err(error) => eprintln!(
                    "(jeeves) cannot evaluate wait for {}: {error}",
                    wait.task_id()
                ),
            }
        }
    });
}

/// Releases the wait with the payload a connector observed, if its task is still suspended on it.
async fn signal(
    host: &dyn TaskWorkerHost,
    condition: &InputCondition,
    observed: Result<Option<serde_json::Value>>,
) -> Result<bool> {
    let Some(data) = observed? else {
        return Ok(false);
    };
    let event =
        jeeves_state::ledger::digest_of(format!("{}:{}", condition.condition_id, data).as_bytes());
    let lock = host.session_write_lock(&format!("task-control:{}", condition.task_id));
    let _guard = lock.lock().await;
    let task = host
        .tasks()
        .get(&condition.task_id)
        .await?
        .context("task is unavailable")?;
    if task.status != jeeves_state::TaskStatus::Suspended
        || task.suspend_reason.as_deref() != Some(INPUT_WAIT_REASON)
    {
        return Ok(false);
    }
    let fresh = ExternalWaits::new(host.pool().clone())
        .signal(
            &condition.condition_id,
            &condition.source,
            &condition.event_key,
            &event,
            &data.to_string(),
        )
        .await?;
    if fresh {
        eprintln!(
            "(jeeves) task {}: authorized connector input arrived",
            condition.task_id
        );
    }
    Ok(fresh)
}
