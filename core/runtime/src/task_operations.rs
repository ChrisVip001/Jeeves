//! Human reconciliation records evidence without executing tools or authorizing continuation.
use crate::events::EventOutlet;
use crate::task_host::{TaskHost, notify};
use crate::task_recovery;
use jeeves_protocol::{
    ErrorObject, TaskOperationsResponse, TaskReconcileParams, ToolOperationView, codes,
};
use jeeves_state::operations::ToolOperations;

pub fn invalid(error: impl std::fmt::Display) -> ErrorObject {
    ErrorObject::new(
        codes::INVALID_PARAMS,
        format!("Operation reconciliation rejected: {error}"),
    )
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

#[cfg(test)]
mod tests {
    use super::{invalid, operation_view};
    use jeeves_protocol::codes;

    fn row(status: &str, preview: Option<&str>) -> jeeves_state::operations::OperationRow {
        jeeves_state::operations::OperationRow {
            id: "op1".into(),
            task_id: Some("t1".into()),
            run_id: Some("r1".into()),
            turn_id: "turn1".into(),
            session_id: "s1".into(),
            round_id: "1".into(),
            tool_use_id: "tu1".into(),
            tool: "read_file".into(),
            input_json: r#"{"path":"a.md"}"#.into(),
            input_digest: "d1".into(),
            origin: "builtin".into(),
            status: status.into(),
            output_digest: None,
            output_preview: preview.map(str::to_string),
            evidence: None,
            started_at: "t0".into(),
            settled_at: Some("t1".into()),
        }
    }

    #[test]
    fn an_unverified_success_is_shown_as_historical_not_confirmed() {
        let view = operation_view(row("succeeded", None), Some("cp".into()))
            .expect("a known status maps to a view");
        assert_eq!(
            serde_json::to_value(view.status).unwrap(),
            "historical_unverified"
        );
        assert_eq!(view.replay_policy, "never");
        assert_eq!(view.checkpoint_digest.as_deref(), Some("cp"));
        assert!(view.arguments.is_object());
    }

    #[test]
    fn a_settled_operation_keeps_its_status_and_digest() {
        let view = operation_view(row("failed", Some("denied")), None)
            .expect("a known status maps to a view");
        assert_eq!(serde_json::to_value(view.status).unwrap(), "failed");
        assert_eq!(view.output_preview.as_deref(), Some("denied"));
        assert!(view.checkpoint_digest.is_none());
    }

    #[test]
    fn malformed_arguments_are_a_client_error_not_a_panic() {
        let mut bad = row("succeeded", Some("ok"));
        bad.input_json = "broken".into();
        let error = operation_view(bad, None).expect_err("malformed stored JSON");
        assert_eq!(error.code, codes::INVALID_PARAMS);
        assert_eq!(invalid("nope").code, codes::INVALID_PARAMS);
    }
}
