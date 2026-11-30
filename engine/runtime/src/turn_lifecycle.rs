use crate::events::EventOutlet;
use crate::task_host::narrow;
use jeeves_protocol::{RetryNotification, ServerNotification};
use std::sync::{
    Arc,
    atomic::{AtomicI32, Ordering},
};

pub fn new_turn_id() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("t{nanos}")
}

pub fn retry_outlet(
    sink: &dyn EventOutlet,
    turn_id: &str,
    retries: Arc<AtomicI32>,
) -> jeeves_provider::retry::NoteSink {
    let counter = retries;
    let sink = sink.clone_box();
    let turn_id = turn_id.to_string();
    Arc::new(move |notice: jeeves_provider::retry::RetryNotice| {
        counter.fetch_add(1, Ordering::Relaxed);
        sink.notification(ServerNotification::Retry(RetryNotification {
            turn_id: turn_id.clone(),
            attempt: narrow(notice.attempt as i64),
            reason: notice.reason.clone(),
            delay_ms: narrow(notice.delay_ms as i64),
        }));
    })
}
