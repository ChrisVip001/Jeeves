//! Workbench facade over the shared checkpoint recovery engine.
use jeeves_runtime::events::EventOutlet;

pub use jeeves_exec_autonomous::resume::{reconcile, resume_turn};

#[cfg(test)]
pub use jeeves_runtime::resume_timing::{age_minutes, humanize};

use crate::Server;
use jeeves_state::CheckpointRow;

pub fn schedule_resume(server: &Server, sink: &dyn EventOutlet, row: CheckpointRow) {
    let server = server.clone();
    let sink = sink.clone_box();
    let turn_id = row.turn_id.clone();
    tokio::spawn(async move {
        eprintln!("(jeeves) task resuming from where it paused: turn {turn_id}");
        resume_turn(&server, sink.as_ref(), row, None).await;
    });
}
