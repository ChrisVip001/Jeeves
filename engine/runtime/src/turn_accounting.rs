//! Bind acceptance commands to the host's authorized execution environment.
use crate::task_host::TaskHost;
use crate::turn_context::TurnFrame;
use jeeves_state::TaskRow;

pub fn verification_runner<H: TaskHost>(
    host: &H,
    frame: &TurnFrame<'_>,
    task: Option<&TaskRow>,
) -> Option<std::sync::Arc<dyn jeeves_verification::verify::CommandRunner>> {
    host.verification_runner(
        frame.session_id,
        frame.turn_id,
        frame.sink,
        frame.turn_cwd.as_deref(),
        task,
    )
}
