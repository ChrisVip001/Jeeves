//! Thin JSON-RPC host for the assistant workbench.
//!
//! The Runtime owns stdio framing, the advisory state lock and per-domain RPC routes. Agent
//! behavior and product state live in `jeeves-assistant::workbench`; `jeeves-protocol` is the
//! only wire contract.

pub mod lock;
pub mod rpc;

pub use jeeves_assistant::workbench::narrow;
pub use jeeves_assistant::workbench::{
    BuiltinTools, EventSink, Frame, MAIN_SESSION, Server, acknowledge_schedule, attach_scheduler,
    builtin_tools, enabled_tools, main_session, open, run_turn, submit_main,
};
pub use rpc::handle;

pub use jeeves_assistant::workbench::{
    capability, connector_settings, connector_tools, connector_wait, hosts, memory_center, models,
    resume, rpc_error, task, turn,
};
#[cfg(feature = "assistant")]
pub use jeeves_assistant::workbench::{pending_approvals, responsibility};

#[cfg(feature = "assistant")]
pub(crate) use jeeves_assistant::workbench::mcp_renewal;
pub use stdio::run_stdio;

mod stdio;

#[cfg(test)]
mod lock_tests;
