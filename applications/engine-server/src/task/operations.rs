//! Human reconciliation records evidence without executing tools or authorizing continuation.
use crate::{EventSink, Server};
use jeeves_protocol::{
    ErrorObject, TaskOperationsResponse, TaskReconcileParams, ToolOperationView, codes,
};
use jeeves_state::operations::ToolOperations;

pub(crate) fn invalid(error: impl std::fmt::Display) -> ErrorObject {
    ErrorObject {
        code: codes::INVALID_PARAMS,
        message: format!("Operation reconciliation rejected: {error}"),
        data: None,
    }
}

pub(crate) async fn inspect(
    server: &Server,
    task_id: &str,
) -> Result<TaskOperationsResponse, ErrorObject> {
    let lock = server.session_write_lock(&format!("task-control:{task_id}"));
    let _guard = lock.lock().await;
    inspect_inner(server, task_id).await
}

async fn inspect_inner(
    server: &Server,
    task_id: &str,
) -> Result<TaskOperationsResponse, ErrorObject> {
    let task = server
        .engine
        .tasks
        .get(task_id)
        .await
        .map_err(invalid)?
        .ok_or_else(|| invalid("Task is unavailable"))?;
    let checkpoint = crate::task::recovery::checkpoint(server, &task).await?;
    jeeves_runtime::lifecycle::restore_intents(
        &server.engine.pool,
        &task,
        checkpoint.as_ref(),
        |session| !server.active_turns(Some(session)).is_empty(),
    )
    .await
    .map_err(invalid)?;
    let rows = ToolOperations::new(server.engine.pool.clone())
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

pub(crate) fn operation_view(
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

pub(crate) fn reconciled_messages(
    cp: &jeeves_state::CheckpointRow,
    operation: &jeeves_state::operations::OperationRow,
    digest: &str,
    resolution: &str,
    evidence: &str,
) -> Result<String, ErrorObject> {
    jeeves_runtime::recovery::reconciled_messages(cp, operation, digest, resolution, evidence)
        .map_err(invalid)
}

pub(crate) async fn reconcile(
    server: &Server,
    sink: &EventSink,
    params: TaskReconcileParams,
) -> Result<TaskOperationsResponse, ErrorObject> {
    let lock = server.session_write_lock(&format!("task-control:{}", params.task_id));
    let _guard = lock.lock().await;
    jeeves_runtime::lifecycle::reconcile(
        &server.engine.pool,
        &params.task_id,
        &params.operation_id,
        &params.checkpoint_digest,
        params.resolution.as_str(),
        &params.evidence,
        |session| !server.active_turns(Some(session)).is_empty(),
    )
    .await
    .map_err(invalid)?;
    eprintln!(
        "(jeeves) operation {} reconciled by the user; task remains stopped",
        params.operation_id
    );
    if let Some(task) = server
        .engine
        .tasks
        .get(&params.task_id)
        .await
        .map_err(invalid)?
    {
        crate::task::notify(
            sink,
            &task,
            Some("Operation reconciled; execution remains stopped"),
        );
    }
    inspect_inner(server, &params.task_id).await
}
