//! Provide the workbench timer, connector ports and execution slot to an Engine wait.
use crate::workbench::{EventSink, Server};
use jeeves_runtime::waits::Wake;

pub fn arm(server: Server, sink: EventSink, wait: Wake) {
    crate::task_waits::arm(Box::new(server), Box::new(sink), wait);
}
