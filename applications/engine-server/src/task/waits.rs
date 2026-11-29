//! Provide the workbench timer, connector ports and execution slot to an Engine wait.
use crate::{EventSink, Server};
use jeeves_runtime::waits::Wake;

pub(crate) fn arm(server: Server, sink: EventSink, wait: Wake) {
    jeeves_assistant::task_waits::arm(Box::new(server), Box::new(sink), wait);
}
