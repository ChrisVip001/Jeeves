//! Provide the workbench timer, connector ports and execution slot to an Engine wait.
use crate::Server;
use jeeves_runtime::events::EventOutlet;
use jeeves_runtime::waits::Wake;

pub fn arm(server: Server, sink: Box<dyn EventOutlet>, wait: Wake) {
    jeeves_runtime::task_waits::arm(Box::new(server), sink, wait);
}
