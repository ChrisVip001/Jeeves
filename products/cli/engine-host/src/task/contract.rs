//! Validate durable constraints before any planning, retrieval, or execution model call.
#[cfg(test)]
use crate::{EventSink, Server};

#[cfg(test)]
pub async fn stop_recovery(
    server: &Server,
    sink: &EventSink,
    row: &jeeves_state::CheckpointRow,
    reason: &str,
) {
    jeeves_runtime::contract::stop_recovery(server, sink, row, reason).await
}
