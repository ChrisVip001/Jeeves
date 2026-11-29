//! Both event sources re-enter the same task recovery and accounting driver.
use crate::Server;
pub(crate) use jeeves_runtime::waits::Wake;

/// Startup: a scheduled firing still pending was claimed but never settled. It is never
/// redelivered; it waits for a human (`schedule acknowledge`) without blocking other jobs.
pub(crate) async fn reconcile_unsettled_schedules(server: &Server) {
    let rows =
        jeeves_state::schedule_completions::ScheduleCompletions::new(server.engine.pool.clone());
    match rows.reconcile_unfinished_turns().await {
        Ok(0) => {}
        Ok(n) => eprintln!("(jeeves) {n} interrupted schedule turns require review"),
        Err(error) => eprintln!("(jeeves) failed to reconcile scheduled turns: {error}"),
    }
}
