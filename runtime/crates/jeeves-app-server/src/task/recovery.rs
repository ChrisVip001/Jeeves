//! Admission uses exact task/run lineage even after attention clears the live heartbeat.
use crate::Server;
use jeeves_protocol::{ErrorObject, codes};
use jeeves_provider::Message;
use jeeves_state::{CheckpointRow, TaskRow};
use std::collections::BTreeMap;

fn blocked(error: impl std::fmt::Display) -> ErrorObject {
    ErrorObject {
        code: codes::INVALID_PARAMS,
        message: format!("Cannot continue task; reconcile its checkpoint first: {error}"),
        data: None,
    }
}

pub(crate) async fn checkpoint(
    server: &Server,
    task: &TaskRow,
) -> Result<Option<CheckpointRow>, ErrorObject> {
    jeeves_react_runtime::lifecycle::checkpoint(&server.pool, task)
        .await
        .map_err(blocked)
}

pub(crate) fn require_known(checkpoint: &CheckpointRow) -> Result<(), ErrorObject> {
    jeeves_react_runtime::lifecycle::require_known(checkpoint).map_err(blocked)
}

pub(crate) fn require_known_messages(messages: &[Message]) -> Result<(), ErrorObject> {
    jeeves_react_runtime::lifecycle::require_known_messages(messages).map_err(blocked)
}

pub(crate) fn pending_tools(
    messages: &[Message],
) -> Result<BTreeMap<&str, (&str, &serde_json::Value)>, ErrorObject> {
    jeeves_react_runtime::recovery::pending_tools(messages).map_err(blocked)
}
