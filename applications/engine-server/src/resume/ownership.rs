use crate::{EventSink, Server};
use jeeves_state::{CheckpointRow, TaskRow};

/// Called while holding the task-control lock, after acquiring the execution slot.
pub(super) async fn can_resume(
    server: &Server,
    sink: &EventSink,
    row: &CheckpointRow,
    task: &TaskRow,
    expected: &str,
) -> bool {
    let held = match crate::hosts::browser::is_held(&server.engine.pool, &task.id).await {
        Ok(held) => held,
        Err(error) => {
            eprintln!("(jeeves) browser hold could not be verified: {error}");
            return false;
        }
    };
    match jeeves_runtime::lifecycle::check_owner(&server.engine.pool, row, &task.id, expected, held)
        .await
    {
        Ok(()) => true,
        Err(error) => {
            eprintln!("(jeeves) recovery stopped: {error}");
            crate::task::notify(sink, task, Some(&error.to_string()));
            false
        }
    }
}
