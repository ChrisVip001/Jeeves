//! Human reconciliation records evidence without executing tools or authorizing continuation.
use crate::{EventSink, Server};
use jeeves_protocol::{
    ErrorObject, TaskOperationsResponse, TaskReconcileParams, ToolOperationView, codes,
};
use jeeves_provider::Message;
use jeeves_state::operations::{Reconciliation, ToolOperations};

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
        .tasks
        .get(task_id)
        .await
        .map_err(invalid)?
        .ok_or_else(|| invalid("Task is unavailable"))?;
    let checkpoint = crate::task::recovery::checkpoint(server, &task).await?;
    if let Some(cp) = checkpoint.as_ref()
        && matches!(
            (task.status, cp.status.as_str()),
            (
                jeeves_state::TaskStatus::Suspended | jeeves_state::TaskStatus::NeedsAttention,
                "suspended"
            ) | (jeeves_state::TaskStatus::Cancelled, "abandoned")
        )
        && server.active_turns(Some(&cp.session_id)).is_empty()
    {
        let messages: Vec<Message> = serde_json::from_str(&cp.messages_json).map_err(invalid)?;
        let pending = crate::task::recovery::pending_tools(&messages)?;
        if !pending.is_empty() {
            let operations: Vec<_> = pending
                .into_iter()
                .map(
                    |(id, (tool, input))| jeeves_state::operations::OperationSnapshot {
                        position: None,
                        proposed_only: false,
                        tool_use_id: id.into(),
                        tool: tool.into(),
                        input_json: input.to_string(),
                        output: None,
                    },
                )
                .collect();
            ToolOperations::new(server.pool.clone())
                .recover_intents(cp, &operations)
                .await
                .map_err(invalid)?;
        }
    }
    let rows = ToolOperations::new(server.pool.clone())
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
    jeeves_react_runtime::recovery::reconciled_messages(cp, operation, digest, resolution, evidence)
        .map_err(invalid)
}

pub(crate) async fn reconcile(
    server: &Server,
    sink: &EventSink,
    params: TaskReconcileParams,
) -> Result<TaskOperationsResponse, ErrorObject> {
    let lock = server.session_write_lock(&format!("task-control:{}", params.task_id));
    let _guard = lock.lock().await;
    let rows = ToolOperations::new(server.pool.clone());
    let operation = rows
        .get(&params.operation_id)
        .await
        .map_err(invalid)?
        .filter(|row| row.task_id.as_deref() == Some(params.task_id.as_str()))
        .ok_or_else(|| invalid("Operation does not belong to this task"))?;
    if !server.active_turns(Some(&operation.session_id)).is_empty() {
        return Err(invalid(
            "Pause the execution and wait for it to stop before reconciling",
        ));
    }
    let cp = server
        .checkpoints
        .get(&operation.turn_id)
        .await
        .map_err(invalid)?
        .ok_or_else(|| invalid("Operation checkpoint is unavailable"))?;
    let messages = reconciled_messages(
        &cp,
        &operation,
        &params.checkpoint_digest,
        params.resolution.as_str(),
        &params.evidence,
    )?;
    rows.reconcile(Reconciliation {
        owner: jeeves_state::operations::OperationOwner::Task(&params.task_id),
        operation_id: &params.operation_id,
        expected_checkpoint_digest: &params.checkpoint_digest,
        resolution: params.resolution.as_str(),
        evidence: &params.evidence,
        messages_json: &messages,
    })
    .await
    .map_err(invalid)?;
    eprintln!(
        "(jeeves) operation {} reconciled by the user; task remains stopped",
        params.operation_id
    );
    if let Some(task) = server.tasks.get(&params.task_id).await.map_err(invalid)? {
        crate::task::notify(
            sink,
            &task,
            Some("Operation reconciled; execution remains stopped"),
        );
    }
    inspect_inner(server, &params.task_id).await
}
