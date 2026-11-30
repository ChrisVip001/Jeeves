//! Generic headless engine host, JSON-RPC server state, edge hosts and extension boundary.

pub mod admin;
mod assistant_host;
pub mod capability;
mod command_check;
pub mod completion_delivery {
    pub use crate::headless::{approval_decisions, flush_completions as flush};
}
pub mod connector_oauth;
pub mod connector_settings;
pub mod connector_tools;
pub mod connector_wait;
pub mod control_lease;
mod edit_check_host;
pub mod error;
pub mod extension;
pub mod headless;
pub mod host;
pub mod hosts;
pub mod lock;
pub mod mcp_renewal;
pub mod memory_center;
mod memory_worker;
pub mod models;
mod permissions;
mod resources;
pub mod resume;
mod route;
pub mod rpc_error;
mod run_route;
pub mod secrets;
pub mod server;
pub mod task;
pub mod task_binding;
pub mod task_dispatch;
pub mod task_waits;
mod trace;
pub mod turn;
mod turn_host;
pub mod wake {
    pub use jeeves_runtime::waits::Wake;
}
mod workbench_types;

pub use crate::error::narrow;
pub use extension::{
    AssistantExtension, BackgroundExtension, ConversationExtension, DocumentExtension,
    EvidenceExtension, NoopAssistant,
};
pub use headless::{MAIN_SESSION, main_session, submit_main};
pub use host::AssistantHost;
pub use workbench_types::{
    ActiveTurn, BuiltinTools, EventSink, FollowUp, Frame, Server, acknowledge_schedule, approval,
    attach_scheduler, builtin_tools, enabled_tools, ledger_writer, open, run_turn,
};

#[cfg(any(test, feature = "test-support"))]
pub mod test_rpc;
#[cfg(any(test, feature = "test-support"))]
pub use self::test_rpc::{handle, rpc};

#[cfg(test)]
pub mod approval_tests;
#[cfg(test)]
pub mod desktop_tests;
#[cfg(test)]
pub mod device_tests;
#[cfg(test)]
pub mod goal_tests;
#[cfg(test)]
pub mod input_control_tests;
#[cfg(test)]
pub mod input_wake_tests;
#[cfg(test)]
pub mod memory_recovery_tests;
#[cfg(test)]
pub mod permissions_tests;
#[cfg(test)]
pub mod recovery_usage_tests;
#[cfg(test)]
pub mod resume_task;
#[cfg(test)]
pub mod resume_tests;
#[cfg(test)]
pub mod runtime_ownership_tests;
#[cfg(test)]
pub mod subagent_tests;
#[cfg(test)]
pub mod task_wake_tests;
#[cfg(test)]
pub mod task_worktree_tests;
#[cfg(test)]
pub mod todo_tests;

/// The workbench host's public surface. Everything an embedding crate may use is listed here;
/// a module or item not named below is private to `jeeves-engine-host`.
pub mod workbench {
    pub use crate::{
        ActiveTurn, BuiltinTools, EventSink, FollowUp, Frame, MAIN_SESSION, Server,
        acknowledge_schedule, approval, attach_scheduler, builtin_tools, capability,
        connector_oauth, connector_settings, connector_tools, connector_wait, enabled_tools,
        headless, hosts, ledger_writer, lock, main_session, mcp_renewal, memory_center, models,
        narrow, open, resume, rpc_error, run_turn, server, submit_main, task, turn,
    };
    #[cfg(any(test, feature = "test-support"))]
    pub use crate::{handle, rpc};
}
