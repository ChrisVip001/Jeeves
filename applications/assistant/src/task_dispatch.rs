//! Workers for human-authorized tasks (`JEEVES_TASK_WORKERS`, default 1); conversational turns keep
//! their own context. Each running task holds a lease that a heartbeat renews; a lease that stops
//! being renewed is swept exactly once.
use crate::host::AssistantHost;
use jeeves_protocol::TurnStartParams;
use jeeves_runtime::{events::EventOutlet, turn_lifecycle::new_turn_id};
use jeeves_state::dispatch::{DispatchOutcome, DispatchRow, TaskDispatch};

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
pub async fn sweep(host: &dyn AssistantHost, sink: &dyn EventOutlet) {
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

pub fn kick(host: Box<dyn AssistantHost>, sink: Box<dyn EventOutlet>) {
    let workers = host.settings().task_workers.clamp(1, 8) as usize;
    for slot in 0..workers {
        spawn_worker(host.clone_host(), sink.clone_box(), slot, workers);
    }
}

fn spawn_worker(
    host: Box<dyn AssistantHost>,
    sink: Box<dyn EventOutlet>,
    slot: usize,
    workers: usize,
) {
    tokio::spawn(async move {
        let lock = host.session_write_lock(&slot_lock_name(slot));
        let _worker = lock.lock().await;
        let queue = TaskDispatch::new(host.pool().clone());
        loop {
            if host.resolved().is_none() {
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
