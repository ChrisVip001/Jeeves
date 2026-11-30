//! Thin JSON-RPC host for the engine workbench.
//!
//! The Runtime owns stdio framing, the advisory state lock and per-domain RPC routes. Generic
//! host state lives in `jeeves-engine-host`; optional assistant product behavior lives in
//! `jeeves-assistant`; `jeeves-protocol` is the only wire contract.

pub mod lock;
pub mod rpc;

pub use jeeves_engine_host::workbench::narrow;
pub use jeeves_engine_host::workbench::{
    BuiltinTools, EventSink, Frame, Server, attach_scheduler, builtin_tools, enabled_tools,
    run_turn,
};
pub use rpc::handle;

#[cfg(feature = "assistant")]
pub use jeeves_assistant::{
    interaction::{MAIN_SESSION, main_session, submit_main},
    pending_approvals, responsibility_rpc as responsibility,
    scheduler::acknowledge as acknowledge_schedule,
};
#[cfg(not(feature = "assistant"))]
pub use jeeves_engine_host::workbench::{
    MAIN_SESSION, acknowledge_schedule, main_session, open, submit_main,
};
pub use jeeves_engine_host::workbench::{
    capability, connector_settings, connector_tools, connector_wait, hosts, memory_center, models,
    resume, rpc_error, task, turn,
};
#[cfg(feature = "assistant")]
pub async fn open(settings: &jeeves_config::Settings) -> anyhow::Result<Server> {
    jeeves_engine_host::workbench::server::runtime::open_with(settings, |server| {
        server.host.extension = std::sync::Arc::new(jeeves_assistant::DefaultAssistant);
    })
    .await
}

pub(crate) use jeeves_engine_host::workbench::mcp_renewal;
pub use stdio::run_stdio;

mod stdio;

#[cfg(test)]
mod lock_tests;
