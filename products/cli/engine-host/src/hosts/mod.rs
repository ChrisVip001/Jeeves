//! Edge hosts the Runtime supervises: a task browser, the selected Mac window and approval push.
//! Their cores live in `jeeves-computer-use` and never receive the JSON-RPC host; this module
//! keeps the RPC methods that need `Server` and the adapters that hand the cores a narrow slice.
pub use jeeves_computer_use::{approval_push, browser, desktop};
mod desktop_rpc;
pub mod devices;

#[cfg(test)]
#[path = "approval_push_tests.rs"]
mod approval_push_tests;
#[cfg(test)]
#[path = "browser_tests.rs"]
mod browser_tests;

use crate::rpc_error::internal;
use jeeves_protocol::{ApprovalRequestedNotification, ErrorObject};
use jeeves_runtime::approval::Pending;
use std::sync::Arc;

/// The runtime's live approval table, shown to push delivery as read-only questions.
struct LivePending(Pending);

impl approval_push::LiveApprovals for LivePending {
    fn question(
        &self,
        turn_id: &str,
        request_id: &str,
    ) -> Result<Option<ApprovalRequestedNotification>, ErrorObject> {
        let pending = self
            .0
            .lock()
            .map_err(|_| internal("Pending approvals unavailable"))?;
        Ok(pending
            .get(turn_id)
            .and_then(|rows| rows.get(request_id))
            .and_then(|waiting| waiting.snapshot()))
    }
}

pub(crate) fn live_approvals(pending: Pending) -> Arc<dyn approval_push::LiveApprovals> {
    Arc::new(LivePending(pending))
}
