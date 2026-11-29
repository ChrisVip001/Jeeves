//! Bind acceptance commands to the workbench's authorized execution environment.
use super::TurnFrame;
use crate::Server;
use jeeves_state::TaskRow;
pub(super) fn verification_runner(
    server: &Server,
    frame: &TurnFrame<'_>,
    task: Option<&TaskRow>,
) -> Option<std::sync::Arc<dyn jeeves_runtime::verification::verify::CommandRunner>> {
    task.filter(|t| t.acceptance_json != "[]").map(|_| {
        server.check_runner(
            server.turn_tool_ctx(
                frame.session_id,
                frame.turn_cwd.clone(),
                server.session_approval(frame.session_id, frame.turn_id, frame.sink),
            ),
            frame.turn_cwd.as_deref(),
            crate::task::worktree::owned(&server.settings().home, task),
        ) as std::sync::Arc<dyn jeeves_runtime::verification::verify::CommandRunner>
    })
}
