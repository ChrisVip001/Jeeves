//! Human reconciliation records evidence without executing tools or authorizing continuation.
use crate::events::EventOutlet;
use crate::task_host::{TaskHost, notify};
use crate::task_recovery;
use jeeves_protocol::{
    ErrorObject, TaskOperationsResponse, TaskReconcileParams, ToolOperationView, codes,
};
use jeeves_state::operations::ToolOperations;

pub fn invalid(error: impl std::fmt::Display) -> ErrorObject {
    ErrorObject {
        code: codes::INVALID_PARAMS,
        message: format!("Operation reconciliation rejected: {error}"),
        data: None,
    }
}

pub async fn inspect<H: TaskHost>(
    host: &H,
    task_id: &str,
) -> Result<TaskOperationsResponse, ErrorObject> {
    let lock = host.session_write_lock(&format!("task-control:{task_id}"));
    let _guard = lock.lock().await;
    inspect_inner(host, task_id).await
}

async fn inspect_inner<H: TaskHost>(
    host: &H,
    task_id: &str,
) -> Result<TaskOperationsResponse, ErrorObject> {
    let task = host
        .tasks()
        .get(task_id)
        .await
        .map_err(invalid)?
        .ok_or_else(|| invalid("Task is unavailable"))?;
    let checkpoint = task_recovery::checkpoint(host.pool(), &task).await?;
    crate::lifecycle::restore_intents(host.pool(), &task, checkpoint.as_ref(), |session| {
        host.has_active_turn(session)
    })
    .await
    .map_err(invalid)?;
    let rows = ToolOperations::new(host.pool().clone())
        .list(task_id)
        .await
        .map_err(invalid)?;
    let digest = checkpoint
        .as_ref()
        .map(|cp| jeeves_state::ledger::digest_of(cp.messages_json.as_bytes()));
    let turn = checkpoint.as_ref().map(|cp| cp.turn_id.as_str());
    Ok(TaskOperationsResponse {
        checkpoint_digest: digest.clone(),
        operations: rows
            .into_iter()
            .map(|row| {
                let snapshot = (Some(row.turn_id.as_str()) == turn)
                    .then(|| digest.clone())
                    .flatten();
                operation_view(row, snapshot)
            })
            .collect::<Result<Vec<_>, ErrorObject>>()?,
    })
}

pub fn operation_view(
    row: jeeves_state::operations::OperationRow,
    checkpoint_digest: Option<String>,
) -> Result<ToolOperationView, ErrorObject> {
    let status =
        serde_json::from_value(serde_json::Value::from(row.evidence_status())).map_err(invalid)?;
    Ok(ToolOperationView {
        id: row.id,
        run_id: row.run_id,
        turn_id: row.turn_id,
        round_id: row.round_id,
        tool_use_id: row.tool_use_id,
        tool: row.tool,
        arguments: serde_json::from_str(&row.input_json).map_err(invalid)?,
        input_digest: row.input_digest,
        origin: row.origin,
        status,
        output_preview: row.output_preview,
        replay_policy: "never".into(),
        output_digest: row.output_digest,
        evidence: row.evidence,
        started_at: row.started_at,
        settled_at: row.settled_at,
        checkpoint_digest,
    })
}

pub fn reconciled_messages(
    cp: &jeeves_state::CheckpointRow,
    operation: &jeeves_state::operations::OperationRow,
    digest: &str,
    resolution: &str,
    evidence: &str,
) -> Result<String, ErrorObject> {
    crate::recovery::reconciled_messages(cp, operation, digest, resolution, evidence)
        .map_err(invalid)
}

pub async fn reconcile<H: TaskHost>(
    host: &H,
    sink: &dyn EventOutlet,
    params: TaskReconcileParams,
) -> Result<TaskOperationsResponse, ErrorObject> {
    let lock = host.session_write_lock(&format!("task-control:{}", params.task_id));
    let _guard = lock.lock().await;
    crate::lifecycle::reconcile(
        host.pool(),
        &params.task_id,
        &params.operation_id,
        &params.checkpoint_digest,
        params.resolution.as_str(),
        &params.evidence,
        |session| host.has_active_turn(session),
    )
    .await
    .map_err(invalid)?;
    eprintln!(
        "(jeeves) operation {} reconciled by the user; task remains stopped",
        params.operation_id
    );
    if let Some(task) = host.tasks().get(&params.task_id).await.map_err(invalid)? {
        notify(
            sink,
            &task,
            Some("Operation reconciled; execution remains stopped"),
        );
    }
    inspect_inner(host, &params.task_id).await
}
