//! Poll a durable task wait using only host-owned capabilities.
use crate::{connector_wait, host::AssistantHost};
use jeeves_protocol::{ServerNotification, TaskUpdatedNotification};
use jeeves_runtime::{
    events::EventOutlet,
    task_worktree,
    waits::{Poll, Wake},
};
use jeeves_state::external_waits::ExternalWaits;

pub fn arm(host: Box<dyn AssistantHost>, sink: Box<dyn EventOutlet>, wait: Wake) {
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
            let coding = task_worktree::owned(&host.settings().home, Some(&task)).is_some();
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
                    if host.resolved().is_some()
                        && host.active_turn_ids(wait.session_id()).is_empty() =>
                {
                    if host.resume_checkpoint(cp, Some(wait.clone())).await {
                        return;
                    }
                }
                Ok(Poll::AwaitInput(input)) if tokio::time::Instant::now() >= next_poll => {
                    if let Some(kind) = connector_wait::kind(&input.source, &input.event_key) {
                        next_poll = tokio::time::Instant::now() + std::time::Duration::from_mins(1);
                        let rows = ExternalWaits::new(host.pool().clone());
                        if connector_wait::poll(&*host, &rows, &input, kind)
                            .await
                            .is_err()
                        {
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
