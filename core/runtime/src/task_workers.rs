//! Workers for human-authorized tasks (`JEEVES_TASK_WORKERS`, default 1); conversational turns keep
//! their own context. Each running task holds a lease that a heartbeat renews; a lease that stops
//! being renewed is swept exactly once.
use crate::{
    events::EventOutlet, task_host::TaskHost, turn_host::BoxFuture, turn_lifecycle::new_turn_id,
    waits::Wake,
};
use jeeves_protocol::{ErrorObject, TurnStartParams};
use jeeves_state::{
    CheckpointRow,
    dispatch::{DispatchOutcome, DispatchRow, TaskDispatch},
    external_waits::InputCondition,
};
use serde_json::Value;

/// What the background task workers and wait pollers need from the process that hosts them.
pub trait TaskWorkerHost: TaskHost + Send + Sync + 'static {
    fn clone_worker_host(&self) -> Box<dyn TaskWorkerHost>;
    /// How many workers may run tasks at once (`JEEVES_TASK_WORKERS`).
    fn task_workers(&self) -> i32;
    /// Workers stop claiming tasks while no model is configured.
    fn has_model(&self) -> bool;
    fn create_session<'a>(
        &'a self,
        session: &'a str,
        title: &'a str,
        cwd: Option<&'a str>,
    ) -> BoxFuture<'a, Result<(), String>>;
    fn bind_task(&self, session: &str, owner: &str) -> Result<(), String>;
    fn execute_task_turn<'a>(
        &'a self,
        params: TurnStartParams,
        sink: &'a dyn EventOutlet,
        row: &'a DispatchRow,
        owner: &'a str,
    ) -> BoxFuture<'a, Result<(), ErrorObject>>;
    fn schedule_resume(&self, sink: &dyn EventOutlet, row: CheckpointRow);
    fn resume_checkpoint(&self, row: CheckpointRow, waiting: Option<Wake>) -> BoxFuture<'_, bool>;
    /// Reads the outside world for an input condition. `None` when no connector serves this
    /// source and event; otherwise the event payload that arrived, if any.
    fn observe_input<'a>(
        &'a self,
        condition: &'a InputCondition,
    ) -> BoxFuture<'a, Option<anyhow::Result<Option<Value>>>>;
}

/// How long a lease lives without a heartbeat, and how often the heartbeat fires.
const LEASE_TTL_SECS: i64 = 30;
const HEARTBEAT: std::time::Duration = std::time::Duration::from_secs(10);

/// Slot 0 keeps the historical lock name: resume and the tests already know it.
pub fn slot_lock_name(slot: usize) -> String {
    if slot == 0 {
        "background-task-worker".into()
    } else {
        format!("background-task-worker:{slot}")
    }
}

/// Renews the lease while a turn runs; dropping it (turn over, or the worker died) stops the renewals.
struct Heartbeat(tokio::task::JoinHandle<()>);
impl Heartbeat {
    fn start(queue: TaskDispatch, row: DispatchRow, owner: String) -> Self {
        Self(tokio::spawn(async move {
            loop {
                tokio::time::sleep(HEARTBEAT).await;
                match queue.heartbeat(&row, &owner, LEASE_TTL_SECS).await {
                    Ok(true) => {}
                    Ok(false) => return,
                    Err(error) => {
                        eprintln!(
                            "(jeeves) task {}: lease heartbeat failed: {error}",
                            row.task_id
                        )
                    }
                }
            }
        }))
    }
}
impl Drop for Heartbeat {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Take away every lease that stopped being renewed. A task with a checkpoint resumes once; one
/// without needs a human. Never silent: each is a stderr line and a task event.
pub async fn sweep(host: &dyn TaskWorkerHost, sink: &dyn EventOutlet) {
    let queue = TaskDispatch::new(host.pool().clone());
    let expired = match queue.expire_stale().await {
        Ok(rows) => rows,
        Err(error) => {
            eprintln!("(jeeves) task lease sweep failed: {error}");
            return;
        }
    };
    for lease in expired {
        eprintln!(
            "(jeeves) task {}: worker {} stopped renewing its lease; recovering",
            lease.task_id, lease.owner
        );
        let _ = host
            .events()
            .append(&lease.task_id, None, "lease_expired", Some(&lease.owner))
            .await;
        match host.checkpoints().get(&lease.turn_id).await {
            Ok(Some(row)) if row.status == "open" => host.schedule_resume(sink, row),
            Ok(Some(_)) | Ok(None) => {}
            Err(error) => eprintln!(
                "(jeeves) could not read the checkpoint for {}: {error}",
                lease.turn_id
            ),
        }
    }
}

pub fn kick(host: Box<dyn TaskWorkerHost>, sink: Box<dyn EventOutlet>) {
    let workers = host.task_workers().clamp(1, 8) as usize;
    for slot in 0..workers {
        spawn_worker(host.clone_worker_host(), sink.clone_box(), slot, workers);
    }
}

fn spawn_worker(
    host: Box<dyn TaskWorkerHost>,
    sink: Box<dyn EventOutlet>,
    slot: usize,
    workers: usize,
) {
    tokio::spawn(async move {
        let lock = host.session_write_lock(&slot_lock_name(slot));
        let _worker = lock.lock().await;
        let queue = TaskDispatch::new(host.pool().clone());
        loop {
            if !host.has_model() {
                return;
            }
            sweep(&*host, &*sink).await;
            let owner = format!("worker-{slot}:{}:{}", std::process::id(), new_turn_id());
            let row = match queue
                .claim_leased(&owner, LEASE_TTL_SECS, workers as i64)
                .await
            {
                Ok(Some(row)) => row,
                Ok(None) => return,
                Err(error) => {
                    eprintln!("(jeeves) task queue claim failed: {error}");
                    return;
                }
            };
            eprintln!(
                "(jeeves) starting queued task {} in {}",
                row.task_id, row.session_id
            );
            if let Ok(Some(task)) = host.tasks().get(&row.task_id).await
                && let Err(error) = host
                    .create_session(
                        &row.session_id,
                        &format!("Task: {}", task.title),
                        task.cwd.as_deref(),
                    )
                    .await
            {
                eprintln!("(jeeves) task execution context could not be named: {error}");
            }
            if let Ok(Some(task)) = host.tasks().get(&row.task_id).await
                && let Some(owner) = task.session_id.as_deref()
                && let Err(error) = host.bind_task(&row.session_id, owner)
            {
                eprintln!("(jeeves) task policy binding failed; worker stopped: {error}");
                return;
            }
            let _beat = Heartbeat::start(queue.clone(), row.clone(), owner.clone());
            let result = host
                .execute_task_turn(
                    TurnStartParams {
                        session_id: Some(row.session_id.clone()),
                        message: row.message.clone(),
                        attachments: match serde_json::from_str(&row.attachments_json) {
                            Ok(attachments) => Some(attachments),
                            Err(error) => {
                                eprintln!(
                                    "(jeeves) invalid task attachments; worker stopped: {error}"
                                );
                                return;
                            }
                        },
                        ..Default::default()
                    },
                    &*sink,
                    &row,
                    &owner,
                )
                .await;
            let outcome = match &result {
                Ok(_) => DispatchOutcome::Completed,
                Err(error) => {
                    eprintln!(
                        "(jeeves) queued task {} stopped: {}",
                        row.task_id, error.message
                    );
                    if error.code == jeeves_protocol::codes::SESSION_BUSY {
                        DispatchOutcome::Busy
                    } else {
                        DispatchOutcome::Failed(&error.message)
                    }
                }
            };
            match queue.settle_claim(&row, &owner, outcome).await {
                Ok(true) => {}
                Ok(false) => eprintln!(
                    "(jeeves) claim for {} expired or changed before acknowledgement",
                    row.turn_id
                ),
                Err(error) => {
                    eprintln!(
                        "(jeeves) task dispatch acknowledgement failed; worker stopped: {error}"
                    );
                    return;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::slot_lock_name;

    #[test]
    fn slot_zero_keeps_the_historical_lock_name() {
        assert_eq!(slot_lock_name(0), "background-task-worker");
        assert_eq!(slot_lock_name(1), "background-task-worker:1");
        assert_ne!(slot_lock_name(1), slot_lock_name(2));
    }
}
