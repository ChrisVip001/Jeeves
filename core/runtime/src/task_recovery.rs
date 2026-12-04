//! Admission uses exact task/run lineage even after attention clears the live heartbeat.
use jeeves_model::Message;
use jeeves_protocol::{ErrorObject, codes};
use jeeves_state::{CheckpointRow, TaskRow};
use std::collections::BTreeMap;

fn blocked(error: impl std::fmt::Display) -> ErrorObject {
    ErrorObject::new(
        codes::INVALID_PARAMS,
        format!("Cannot continue task; reconcile its checkpoint first: {error}"),
    )
}

pub async fn checkpoint(
    pool: &sqlx::sqlite::SqlitePool,
    task: &TaskRow,
) -> Result<Option<CheckpointRow>, ErrorObject> {
    crate::lifecycle::checkpoint(pool, task)
        .await
        .map_err(blocked)
}

pub fn pending_tools(
    messages: &[Message],
) -> Result<BTreeMap<&str, (&str, &serde_json::Value)>, ErrorObject> {
    crate::recovery::pending_tools(messages).map_err(blocked)
}
