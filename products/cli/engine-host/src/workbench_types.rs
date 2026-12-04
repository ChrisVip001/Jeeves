//! `jeeves-engine-host` — the JSON-RPC server host, the process where Jeeves's engine lives.
use crate::server::{EngineHandles, HostConfig, SessionControls};
use jeeves_loop::{Interrupt, Steering};
use jeeves_runtime::events::EventOutlet;
use std::sync::{Arc, Mutex};

pub use crate::headless::acknowledge_schedule;
pub use jeeves_runtime::{approval, ledger_writer};
pub fn attach_scheduler(server: &Server) {
    server
        .host
        .extension
        .attach_scheduler(Box::new(server.clone()));
}
pub use crate::server::events::{EventSink, Frame};
pub use crate::server::open;
pub use crate::server::tools::enabled_tools;
pub use crate::server::tools::{BuiltinTools, builtin_tools};
pub use crate::turn::run_turn;

/// Outcome of `turn/follow-up`: queued (with its position), nothing to wait for, or a storage
/// failure. Three different things to tell a person; one enum instead of a bare `Result`.
pub enum FollowUp {
    Queued(i32),
    Idle,
    Failed(String),
}

/// A turn that is in flight: the cancellation token plus the two facts `turn/list` answers with.
/// One record instead of a second side table — two maps keyed by turn_id would eventually disagree.
pub struct ActiveTurn {
    pub interrupt: Arc<Interrupt>,
    /// RFC 3339 with offset, captured at registration.
    pub started_at: String,
    /// Sentences added while this turn runs (`turn/steer`). The loop folds them in at the next
    /// iteration boundary; the transcript reads them all afterwards.
    pub steering: Arc<Mutex<Steering>>,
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
    pub engine: EngineHandles,
    /// The live conversation: running turns, their locks, approvals and session-scoped memory.
    pub sessions: SessionControls,
    /// What the host booted with and what it attached: settings, models, tools and executors.
    pub host: HostConfig,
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
        self.home()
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
        sink: &dyn EventOutlet,
        turn_cwd: Option<&std::path::Path>,
        task: Option<&jeeves_state::TaskRow>,
    ) -> Option<Arc<dyn jeeves_verify::verify::CommandRunner>> {
        task.filter(|task| task.acceptance_json != "[]")
            .map(|task| {
                self.check_runner(
                    self.turn_tool_ctx(
                        session_id,
                        turn_cwd.map(std::path::Path::to_path_buf),
                        self.session_approval(session_id, turn_id, sink),
                    ),
                    turn_cwd,
                    jeeves_runtime::task_worktree::owned(&self.home(), Some(task)),
                ) as Arc<dyn jeeves_verify::verify::CommandRunner>
            })
    }
}

impl jeeves_runtime::task_inputs::TaskInputHost for Server {
    fn is_supported_connector_wait(&self, source: &str, event_key: &str) -> bool {
        let settings = self.settings();
        settings.permits_network()
            && settings.has_capability("personal-ops")
            && jeeves_personal_ops::input_wait::kind(source, event_key).is_some()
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
        sink: &'a dyn EventOutlet,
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
