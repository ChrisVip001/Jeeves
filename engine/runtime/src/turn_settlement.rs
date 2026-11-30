use crate::events::EventOutlet;
use crate::task_host::{TaskHost, internal};
use crate::turn_state::FinishedTurn;
use jeeves_protocol::{ErrorObject, ServerNotification, TurnSuspendedNotification};
use jeeves_state::TaskRow;
use std::{future::Future, pin::Pin};

pub use crate::settlement::Settlement;
use crate::settlement::{Outcome, settle};

pub trait SettlementHost: TaskHost {
    fn take_suspending(&self, turn_id: &str) -> bool;
    fn review_at_delivery<'a>(
        &'a self,
        task: &'a TaskRow,
        run: &'a str,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>>;
    fn publish_state<'a>(
        &'a self,
        sink: &'a dyn EventOutlet,
        row: &'a TaskRow,
        reason: Option<&'a str>,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>>;
}

pub async fn settle_task<H: SettlementHost + Sync>(
    host: &H,
    sink: &dyn EventOutlet,
    t: &mut FinishedTurn<'_>,
) -> Result<Settlement, ErrorObject> {
    let task = host.tasks().by_turn(&t.turn_id).await.map_err(internal)?;
    let lock = task
        .as_ref()
        .map(|task| host.session_write_lock(&format!("task-control:{}", task.id)));
    let _guard = match &lock {
        Some(lock) => Some(lock.lock().await),
        None => None,
    };
    let settlement = settle(
        host.pool(),
        Outcome {
            session_id: &t.session_id,
            turn_id: &t.turn_id,
            result: &t.result,
            run_id: t.run_id.as_deref(),
            goal_status: t.goal_status.as_deref(),
            goal_rounds: t.goal_rounds,
            decision: t.decision.take(),
            paused: host.take_suspending(&t.turn_id),
        },
        async {
            if let (Some(task), Some(run)) = (&task, t.run_id.as_deref())
                && let Err(error) = host.review_at_delivery(task, run).await
            {
                eprintln!(
                    "(jeeves) task {}: Git delivery review unavailable: {error}",
                    task.id
                );
            }
        },
    )
    .await
    .map_err(internal)?;
    if let Some(task) = settlement.carried_task.as_ref()
        && let Ok(Some(current)) = host.tasks().get(&task.id).await
    {
        host.publish_state(sink, &current, settlement.task_reason.as_deref())
            .await;
    }
    if let Some(reason) = settlement.suspended_reason {
        sink.notification(ServerNotification::TurnSuspended(
            TurnSuspendedNotification {
                turn_id: t.turn_id.clone(),
                session_id: t.session_id.clone(),
                reason: reason.to_owned(),
            },
        ));
    }
    Ok(settlement)
}
