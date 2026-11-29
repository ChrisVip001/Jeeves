use super::FinishedTurn;
use crate::{EventSink, Server, rpc_error::internal};
use jeeves_protocol::{ErrorObject, ServerNotification, TurnSuspendedNotification};
pub(super) use jeeves_runtime::settlement::Settlement;
use jeeves_runtime::settlement::{Outcome, settle};

pub(super) async fn settle_task(
    server: &Server,
    sink: &EventSink,
    t: &mut FinishedTurn<'_>,
) -> Result<Settlement, ErrorObject> {
    let task = server
        .engine
        .tasks
        .by_turn(&t.turn_id)
        .await
        .map_err(internal)?;
    let lock = task
        .as_ref()
        .map(|task| server.session_write_lock(&format!("task-control:{}", task.id)));
    let _guard = match &lock {
        Some(lock) => Some(lock.lock().await),
        None => None,
    };
    let settlement = settle(
        &server.engine.pool,
        Outcome {
            session_id: &t.session_id,
            turn_id: &t.turn_id,
            result: &t.result,
            run_id: t.run_id.as_deref(),
            goal_status: t.goal_status.as_deref(),
            goal_rounds: t.goal_rounds,
            decision: t.decision.take(),
            paused: server.take_suspending(&t.turn_id),
        },
        async {
            if let (Some(task), Some(run)) = (&task, t.run_id.as_deref())
                && let Err(error) = crate::task::review::at_delivery(server, task, run).await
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
        && let Ok(Some(current)) = server.engine.tasks.get(&task.id).await
    {
        crate::task::publish_state(server, sink, &current, settlement.task_reason.as_deref()).await;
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
