//! Workbench facade over the shared checkpoint recovery engine.

pub use jeeves_harness::resume::{reconcile, resume_turn};

#[cfg(test)]
pub(crate) use jeeves_runtime::resume_timing::{age_minutes, humanize};

use crate::{EventSink, Server};
use jeeves_state::CheckpointRow;

pub(crate) fn schedule_resume(server: &Server, sink: &EventSink, row: CheckpointRow) {
    let server = server.clone();
    let sink = sink.clone();
    let turn_id = row.turn_id.clone();
    tokio::spawn(async move {
        eprintln!("(jeeves) task resuming from where it paused: turn {turn_id}");
        resume_turn(&server, &sink, row, None).await;
    });
}
