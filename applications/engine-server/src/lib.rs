//! Thin process host for `jeeves-assistant::workbench`.
//!
//! The Runtime owns stdio framing and the advisory state lock. Agent behavior, RPC routing and
//! host assembly live in the assistant workbench; `jeeves-protocol` is the only wire contract.

pub mod lock;

pub use jeeves_assistant::workbench::narrow;
pub use jeeves_assistant::workbench::{
    BuiltinTools, EventSink, Frame, MAIN_SESSION, Server, acknowledge_schedule, attach_scheduler,
    builtin_tools, enabled_tools, handle, main_session, open, run_turn, submit_main,
};

pub use jeeves_assistant::workbench::{
    capability, connector_settings, connector_tools, connector_wait, hosts, memory_center, models,
    pending_approvals, responsibility, resume, rpc, rpc_error, task, turn,
};

pub(crate) use jeeves_assistant::workbench::mcp_renewal;
pub use stdio::run_stdio;

mod stdio;

#[cfg(test)]
mod lock_tests;
