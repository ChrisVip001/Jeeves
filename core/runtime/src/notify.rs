//! Consumer-owned notification port for Runtime events that should reach a human out-of-band.

use std::future::Future;
use std::pin::Pin;

/// Things a human should see out-of-band.
#[derive(Debug, Clone)]
pub enum NotifyEvent {
    ApprovalRequested {
        turn_id: String,
        tool: String,
        args_preview: String,
        reason: String,
    },
    JobFinished {
        id: String,
        command: String,
        status: String,
        exit_code: Option<i32>,
    },
    ScheduleRan {
        name: String,
        status: String,
        preview: String,
    },
    TaskFinished {
        id: String,
        title: String,
        status: String,
        reason: String,
    },
    GoalFinished {
        session_id: String,
        status: String,
        reason: String,
    },
}

/// A bounded, non-queued delivery sees the receiver's response directly.
pub type SingleDelivery<'a> = Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>>;

/// Out-of-band notifier implemented by the product host.
pub trait Notifier: Send + Sync {
    fn notify(&self, event: NotifyEvent);
    /// Accepted for delivery (configured completion notices are persisted before success).
    fn enqueue(&self, event: NotifyEvent) -> Result<(), String> {
        self.notify(event);
        Ok(())
    }
    /// Stable producer receipt. Persistent adapters deduplicate it across worker restarts.
    fn enqueue_once(&self, _key: &str, event: NotifyEvent) -> Result<(), String> {
        self.enqueue(event)
    }
    /// Attempt an explicitly selected scheduled proposal once, without the durable retry queue.
    /// Returning success means the receiver accepted it, not merely that it entered a queue.
    fn send_once(&self, _text: String) -> SingleDelivery<'_> {
        Box::pin(async { Err("notifier does not support one-shot delivery".into()) })
    }
    /// Opaque destination pointer; never contains the webhook credential.
    fn delivery_target(&self) -> Option<String> {
        None
    }
}
