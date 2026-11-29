//! `jeeves-app-server` — the JSON-RPC server, the process where Jeeves's brain lives.
//!
//! The fulcrum of the whole three-language architecture: **only this process opens state.db**.
//! The CLI, dashboard, chat gateway, and Python SDK are all its clients, speaking newline-delimited
//! JSON-RPC over stdio. Therefore:
//!
//!   * the problem of sharing a SQLite connection across threads does not exist (no sharing needed at all);
//!   * async exists in exactly one place, the server (the gateway can stay TypeScript, using the existing ecosystem);
//!   * state is single: clients in any language all see the same memory.
//!
//! P2b added streaming: every time the model emits a chunk of text, the client immediately receives a `textDelta`.
//! All outbound output (notifications and responses) converges into one channel, written to stdout by the
//! single writer — order is thereby guaranteed, and no concurrent write can corrupt a line.
//!
//! It can start even without a configured key: memory and session methods work as usual, only `turn/*`
//! reports PROVIDER_ERROR, telling the caller where to get a key.

#[cfg(feature = "assistant")]
mod assistant_host;
mod capability;
mod command_check;
mod completion_delivery {
    #[cfg(not(feature = "assistant"))]
    pub(crate) use crate::headless::{approval_decisions, flush_completions as flush};
    #[cfg(feature = "assistant")]
    #[cfg(test)]
    pub(crate) use jeeves_assistant::completion_delivery::deliver;
    #[cfg(feature = "assistant")]
    pub(crate) use jeeves_assistant::completion_delivery::{approval_decisions, flush};
}
mod connector_oauth;
mod connector_settings;
mod connector_tools;
mod connector_wait;
mod control_lease;
mod edit_check_host;
#[cfg(not(feature = "assistant"))]
mod headless;
mod hosts;
#[cfg(feature = "assistant")]
mod interaction;
mod rpc;
#[cfg(not(feature = "assistant"))]
pub use headless::{MAIN_SESSION, main_session};
#[cfg(feature = "assistant")]
pub use interaction::{MAIN_SESSION, main_session, submit_main};
/// Guardian lock: only one app-server per home (`jeeves_app_server::lock`).
pub mod lock;
mod mcp_renewal;
pub mod memory_center;
#[cfg(test)]
mod memory_center_tests;
mod memory_worker;
pub mod models;
#[cfg(feature = "assistant")]
mod pending_approvals;
mod permissions;
#[cfg(test)]
mod permissions_tests;

mod resources;
#[cfg(feature = "assistant")]
mod responsibility;
mod resume;
#[cfg(test)]
mod resume_task;
mod route;
mod rpc_error;
mod run_route;
#[cfg(feature = "assistant")]
mod scheduler;
mod server;
mod stdio;
mod task;
mod trace;
mod turn;
mod turn_host;
mod wake {
    pub(crate) use jeeves_runtime::waits::Wake;
}

#[cfg(test)]
#[path = "resume_tests.rs"]
mod resume_tests;

#[cfg(test)]
#[path = "approval_tests.rs"]
mod approval_tests;

#[cfg(test)]
#[path = "todo_tests.rs"]
mod todo_tests;

#[cfg(test)]
#[path = "lock_tests.rs"]
mod lock_tests;

#[cfg(test)]
#[path = "goal_tests.rs"]
mod goal_tests;

#[cfg(test)]
#[path = "subagent_tests.rs"]
mod subagent_tests;

use jeeves_loop::{Interrupt, Steering};
use server::{EngineHandles, HostConfig, SessionControls};
use std::sync::{Arc, Mutex};

pub(crate) use jeeves_runtime::{approval, ledger_writer};
pub use rpc::handle;
#[cfg(feature = "assistant")]
pub use scheduler::acknowledge as acknowledge_schedule;
#[cfg(feature = "assistant")]
pub fn attach_scheduler(host: Box<dyn jeeves_assistant::host::AssistantHost>) {
    use jeeves_assistant::extension::{AssistantExtension, DefaultAssistant};
    <DefaultAssistant as AssistantExtension<Server>>::attach_scheduler(&DefaultAssistant, host);
}
#[cfg(not(feature = "assistant"))]
pub fn attach_scheduler(_host: ()) {}
pub use server::events::{EventSink, Frame};
pub use server::open;
pub(crate) use server::tools::enabled_tools;
pub(crate) use server::tools::{BuiltinTools, builtin_tools};
pub use stdio::run_stdio;
pub use turn::run_turn;

/// Outcome of `turn/follow-up`: queued (with its position), nothing to wait for, or a storage
/// failure. Three different things to tell a person; one enum instead of a bare `Result`.
pub(crate) enum FollowUp {
    Queued(i32),
    Idle,
    Failed(String),
}

/// A turn that is in flight: the cancellation token plus the two facts `turn/list` answers with.
/// One record instead of a second side table — two maps keyed by turn_id would eventually disagree.
pub(crate) struct ActiveTurn {
    pub(crate) interrupt: Arc<Interrupt>,
    /// RFC 3339 with offset, captured at registration.
    pub(crate) started_at: String,
    /// Sentences added while this turn runs (`turn/steer`). The loop folds them in at the next
    /// iteration boundary; the transcript reads them all afterwards.
    pub(crate) steering: Arc<Mutex<Steering>>,
}

/// Everything the server holds.
///
/// `resolved` is an `Option`: it must be able to start without a configured key. Memory and sessions
/// do not depend on the model; only `turn/*` needs it — and that is when "missing key" gets spelled out.
///
/// `settings` / `resolved` sit in `RwLock`s: `config/write` changes them while running, and the next
/// turn after the change uses the new values — no process restart needed. The lock only guards the few
/// microseconds of read-modify-write; there is no await inside.
///
/// `turns` is the cancellation-token table of running turns: `turn/interrupt` finds one by turn_id
/// and flips the switch. A finished turn (success or failure) is removed. Each entry also carries
/// the session it belongs to, because `turn/list` is asked **by session** — a table keyed only by
/// turn_id cannot answer "is this conversation running right now".
///
/// `Clone`: every field is a handle (Arc / connection pool / config); copying one does not copy state.
/// The full_agent node in the graph is a 'static closure and can only hold what it owns —
/// what it holds is exactly this clone.
#[derive(Clone)]
pub struct Server {
    /// Handles into the one store: the pool and every typed table handle.
    pub(crate) engine: EngineHandles,
    /// The live conversation: running turns, their locks, approvals and session-scoped memory.
    pub(crate) sessions: SessionControls,
    /// What the host booted with and what it attached: settings, models, tools and executors.
    pub(crate) host: HostConfig,
}

impl jeeves_runtime::task_host::TaskHost for Server {
    fn pool(&self) -> &sqlx::sqlite::SqlitePool {
        &self.engine.pool
    }

    fn tasks(&self) -> &jeeves_state::Tasks {
        &self.engine.tasks
    }

    fn artifacts(&self) -> &jeeves_state::Artifacts {
        &self.engine.artifacts
    }

    fn completions(&self) -> &jeeves_state::completions::Completions {
        &self.engine.completions
    }

    fn checkpoints(&self) -> &jeeves_state::Checkpoints {
        &self.engine.checkpoints
    }

    fn runs(&self) -> &jeeves_state::Runs {
        &self.engine.runs
    }

    fn usage(&self) -> &jeeves_state::Usage {
        &self.engine.usage
    }

    fn plan_snapshot<'a>(
        &'a self,
        task_id: &'a str,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = Result<Option<serde_json::Value>, String>> + Send + 'a,
        >,
    > {
        Box::pin(async move {
            Ok(
                jeeves_harness::planning::restore(&self.engine.steps, task_id)
                    .await
                    .map_err(|error| error.to_string())?
                    .map(|plan| serde_json::json!({"version":plan.version,"steps":plan.steps})),
            )
        })
    }

    fn home(&self) -> std::path::PathBuf {
        self.settings().home
    }

    fn session_write_lock(&self, session_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.session_write_lock(session_id)
    }

    fn active_turn_ids(&self, session_id: &str) -> Vec<String> {
        self.active_turns(Some(session_id))
            .into_iter()
            .map(|row| row.0)
            .collect()
    }

    fn verification_runner(
        &self,
        session_id: &str,
        turn_id: &str,
        sink: &crate::EventSink,
        turn_cwd: Option<&std::path::Path>,
        task: Option<&jeeves_state::TaskRow>,
    ) -> Option<Arc<dyn jeeves_verification::verify::CommandRunner>> {
        task.filter(|task| task.acceptance_json != "[]")
            .map(|task| {
                self.check_runner(
                    self.turn_tool_ctx(
                        session_id,
                        turn_cwd.map(std::path::Path::to_path_buf),
                        self.session_approval(session_id, turn_id, sink),
                    ),
                    turn_cwd,
                    jeeves_runtime::task_worktree::owned(&self.settings().home, Some(task)),
                ) as Arc<dyn jeeves_verification::verify::CommandRunner>
            })
    }
}

impl jeeves_runtime::task_inputs::TaskInputHost for Server {
    fn is_supported_connector_wait(&self, source: &str, event_key: &str) -> bool {
        crate::connector_wait::kind(source, event_key).is_some()
    }

    fn task_view<'a>(
        &'a self,
        row: &'a jeeves_state::TaskRow,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<jeeves_protocol::AgentTaskView, jeeves_protocol::ErrorObject>,
                > + Send
                + 'a,
        >,
    > {
        Box::pin(crate::task::view(self, row))
    }
}

impl jeeves_runtime::turn_settlement::SettlementHost for Server {
    fn take_suspending(&self, turn_id: &str) -> bool {
        self.take_suspending(turn_id)
    }

    fn review_at_delivery<'a>(
        &'a self,
        task: &'a jeeves_state::TaskRow,
        run: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + Send + 'a>> {
        Box::pin(crate::task::review::at_delivery(self, task, run))
    }

    fn publish_state<'a>(
        &'a self,
        sink: &'a crate::EventSink,
        row: &'a jeeves_state::TaskRow,
        reason: Option<&'a str>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
        Box::pin(crate::task::publish_state(self, sink, row, reason))
    }
}

impl jeeves_runtime::turn_context::TurnStores for Server {
    fn chat(&self) -> &jeeves_state::Chat {
        &self.engine.chat
    }

    fn facts(&self) -> &jeeves_state::Facts {
        &self.engine.facts
    }

    fn episodes(&self) -> &jeeves_state::Episodes {
        &self.engine.episodes
    }

    fn settings(&self) -> jeeves_config::Settings {
        self.settings()
    }

    fn session_write_lock(&self, session_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.session_write_lock(session_id)
    }
}

#[cfg(test)]
mod completion_tests;

#[cfg(test)]
mod input_wake_tests;

#[cfg(test)]
mod task_wake_tests;
#[cfg(test)]
mod task_worktree_tests;

#[cfg(test)]
mod input_control_tests;

#[cfg(test)]
mod runtime_ownership_tests;

#[cfg(test)]
mod recovery_usage_tests;

#[cfg(test)]
mod memory_recovery_tests;

#[cfg(not(feature = "assistant"))]
pub(crate) use headless::narrow;
#[cfg(feature = "assistant")]
pub(crate) use jeeves_assistant::error::narrow;

#[cfg(test)]
mod pending_approval_tests;

#[cfg(test)]
mod device_tests;

#[cfg(test)]
mod desktop_tests;
