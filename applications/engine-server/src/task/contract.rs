//! Validate durable constraints before any planning, retrieval, or execution model call.
use crate::{EventSink, Server};
use jeeves_protocol::{ErrorObject, codes};
use jeeves_state::TaskRow;
use jeeves_verification::verify::Acceptance;

pub(crate) use jeeves_runtime::contract::{checkpoint_usage, validate};
pub(crate) async fn charge_checkpoint(
    server: &Server,
    row: &jeeves_state::CheckpointRow,
    usage: jeeves_provider::Usage,
) -> Result<(), String> {
    jeeves_runtime::contract::charge_checkpoint(&server.engine.pool, row, usage).await
}

pub(crate) async fn admit(
    server: &Server,
    sink: &EventSink,
    task: &TaskRow,
) -> Result<Vec<Acceptance>, ErrorObject> {
    let validation = jeeves_runtime::contract::preflight(&server.engine.pool, task).await;
    match validation {
        Ok(acceptance) => Ok(acceptance),
        Err(reason) => {
            eprintln!("(jeeves) task {} admission stopped: {reason}", task.id);
            if let Ok(Some(current)) = server.engine.tasks.get(&task.id).await {
                crate::task::notify(sink, &current, Some(&reason));
            }
            Err(ErrorObject {
                code: codes::INVALID_PARAMS,
                message: format!("Task execution stopped: {reason}"),
                data: None,
            })
        }
    }
}

pub(crate) async fn stop_recovery(
    server: &Server,
    sink: &EventSink,
    row: &jeeves_state::CheckpointRow,
    reason: &str,
) {
    if let Err(error) = jeeves_runtime::contract::hold(&server.engine.pool, row, reason).await {
        eprintln!("(jeeves) recovery review could not be committed: {error}");
        return;
    }
    if let Some(id) = &row.run_id
        && let Ok(Some(run)) = server.engine.runs.get(id).await
        && let Ok(Some(task)) = server.engine.tasks.get(&run.task_id).await
    {
        crate::task::notify(sink, &task, task.last_stop_reason.as_deref());
    }
}

#[cfg(test)]
mod tests {
    use super::checkpoint_usage;

    #[test]
    fn stored_usage_accepts_legacy_counters_but_rejects_corruption() {
        assert_eq!(checkpoint_usage("{}").unwrap().input_tokens, 0);
        let usage = checkpoint_usage(r#"{"input_tokens":12,"cache_read_input_tokens":3}"#).unwrap();
        assert_eq!(usage.input_tokens, 12);
        assert_eq!(usage.cache_read_input_tokens, 3);
        for invalid in [
            "null",
            "[]",
            "broken",
            r#"{"input_tokens":-1}"#,
            r#"{"output_tokens":"ten"}"#,
        ] {
            assert!(checkpoint_usage(invalid).is_err(), "{invalid}");
        }
    }
}
