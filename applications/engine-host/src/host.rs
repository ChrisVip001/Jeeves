//! Narrow capabilities the product layer may use from a JSON-RPC host.
use jeeves_config::Settings;
use jeeves_protocol::{
    AgentTaskView, ApprovalRequestedNotification, ErrorObject, SessionPermissionResponse,
    SessionPermissionSetParams, TaskActionParams, TaskCreateParams, TaskEnvelope, TurnStartParams,
};
use jeeves_provider::{Resolved, catalog::Catalog};
pub use jeeves_runtime::events::EventOutlet;
use jeeves_runtime::permissions::Policies;
use jeeves_state::{
    Artifacts, Checkpoints, Episodes, Facts, Steps, Tasks, completions::Completions,
};
use jeeves_tools::{ToolCtx, ToolRegistry, approval::ApprovalBroker, notify::Notifier};
use sqlx::sqlite::SqlitePool;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex as AsyncMutex;

/// A live approval question the product layer may display or settle.
#[derive(Clone)]
pub struct PendingApprovalSnapshot {
    pub turn_id: String,
    pub request: ApprovalRequestedNotification,
    pub remaining: Duration,
}

/// The host slice owned by `applications/engine-server`, never by `engine/*`.
pub trait AssistantHost: Send + Sync + 'static {
    fn clone_host(&self) -> Box<dyn AssistantHost>;
    fn pool(&self) -> &SqlitePool;
    fn tasks(&self) -> &Tasks;
    fn steps(&self) -> &Steps;
    fn events(&self) -> &jeeves_state::Events;
    fn checkpoints(&self) -> &Checkpoints;
    fn artifacts(&self) -> &Artifacts;
    fn facts(&self) -> &Facts;
    fn episodes(&self) -> &Episodes;
    fn grants(&self) -> &jeeves_state::Grants;
    fn completions(&self) -> &Arc<Completions>;
    fn completion_lock(&self) -> &Arc<AsyncMutex<()>>;
    fn catalog(&self) -> &Arc<Catalog>;
    fn policies(&self) -> &Arc<Policies>;
    fn tools(&self) -> &Arc<ToolRegistry>;
    fn settings(&self) -> Settings;
    /// The home directory, without copying the rest of the settings.
    fn home(&self) -> std::path::PathBuf;
    fn resolved(&self) -> Option<Resolved>;
    fn notifier(&self) -> Option<Arc<dyn Notifier>>;

    fn session_write_lock(&self, key: &str) -> Arc<AsyncMutex<()>>;
    fn active_turn_ids(&self, session_id: &str) -> Vec<String>;
    fn create_session<'a>(
        &'a self,
        session: &'a str,
        title: &'a str,
        cwd: Option<&'a str>,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>>;
    fn bind_task(&self, session: &str, owner: &str) -> Result<(), String>;
    fn session_cwd<'a>(
        &'a self,
        session: &'a str,
    ) -> Pin<Box<dyn Future<Output = Option<PathBuf>> + Send + 'a>>;
    fn home_capacity(&self) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>>;
    fn resume_checkpoint<'a>(
        &'a self,
        row: jeeves_state::CheckpointRow,
        waiting: Option<crate::wake::Wake>,
    ) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>>;
    fn start_input(&self, cwd: Option<&Path>) -> Result<String, ErrorObject>;
    fn tool_ctx(
        &self,
        session_id: &str,
        cwd: Option<PathBuf>,
        approval: Option<Arc<dyn ApprovalBroker>>,
    ) -> ToolCtx;
    fn responsibility_tools(&self, home: &Path) -> ToolRegistry;
    fn approval_bridge(
        &self,
        turn_id: &str,
        sink: &dyn EventOutlet,
    ) -> Option<Arc<dyn ApprovalBroker>>;
    fn pending_approvals(&self) -> Vec<PendingApprovalSnapshot>;
    fn clear_pending_approval(&self, key: &str) -> Vec<String>;
    fn execute_task_turn<'a>(
        &'a self,
        params: TurnStartParams,
        sink: &'a dyn EventOutlet,
        row: &'a jeeves_state::dispatch::DispatchRow,
        owner: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), ErrorObject>> + Send + 'a>>;
    fn schedule_resume(&self, sink: &dyn EventOutlet, row: jeeves_state::CheckpointRow);
    fn task_view<'a>(
        &'a self,
        task: &'a jeeves_state::TaskRow,
    ) -> Pin<Box<dyn Future<Output = Result<AgentTaskView, ErrorObject>> + Send + 'a>>;
    fn flush_completion_notices(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>>;

    fn runs(&self) -> &jeeves_state::Runs;
    fn approval_log(&self) -> &jeeves_state::Approvals;
    /// `(turn_id, session_id, started_at)` of running turns, oldest first.
    fn active_turns(&self, session: Option<&str>) -> Vec<(String, String, String)>;
    /// `false` = no such live turn.
    fn interrupt_turn(&self, turn_id: &str) -> bool;
    /// Refuse the turn's waiting `send` approvals: the instruction they acted on was revised.
    fn withdraw_superseded_sends(&self, turn_id: &str);
    /// The live approval questions of these turns, each paired with the label given for its turn.
    fn approval_requests_for(
        &self,
        turns: &[(String, String)],
    ) -> Vec<(String, ApprovalRequestedNotification)>;
    /// Questions that outlived a restart and still wait for an answer.
    fn restored_approvals(&self) -> Vec<jeeves_state::grants::PendingRow>;
    /// Answer a live or restored question; `Err` when the answered version is stale.
    fn answer_approval<'a>(
        &'a self,
        answer: ApprovalAnswer<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<bool, String>> + Send + 'a>>;
    /// Tell clients the task changed, and wake dependents of a finished task.
    fn publish_task_state<'a>(
        &'a self,
        sink: &'a dyn EventOutlet,
        row: &'a jeeves_state::TaskRow,
        reason: Option<&'a str>,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>>;
    fn cancel_task<'a>(
        &'a self,
        sink: &'a dyn EventOutlet,
        params: TaskActionParams,
    ) -> Pin<Box<dyn Future<Output = Result<TaskEnvelope, ErrorObject>> + Send + 'a>>;
    fn create_task<'a>(
        &'a self,
        params: TaskCreateParams,
        handoff: Option<&'a dyn crate::task::HandoffCommit>,
    ) -> Pin<Box<dyn Future<Output = Result<TaskEnvelope, ErrorObject>> + Send + 'a>>;
    /// Wake the task workers: a queued task may now be runnable.
    fn kick_dispatch(&self, sink: &dyn EventOutlet);
    fn chat(&self) -> &jeeves_state::Chat;
    fn ledger(&self) -> &jeeves_state::Ledger;
    fn permission_view<'a>(
        &'a self,
        session: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<SessionPermissionResponse, ErrorObject>> + Send + 'a>>;
    fn set_permission<'a>(
        &'a self,
        params: SessionPermissionSetParams,
        sink: &'a dyn EventOutlet,
    ) -> Pin<Box<dyn Future<Output = Result<SessionPermissionResponse, ErrorObject>> + Send + 'a>>;
    /// Wait for an execution slot for durable work, keeping its claim while waiting. The slot is
    /// held until [`DurableTurn::slot`] is dropped; dropping it also drains the session's queue.
    fn reserve_durable_turn<'a>(
        &'a self,
        turn_id: &'a str,
        session_id: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<DurableTurn<'a>, String>> + Send + 'a>>;
    /// Run one direct turn and answer the request `id` on `sink` when it settles.
    fn run_direct_turn<'a>(
        &'a self,
        params: TurnStartParams,
        id: jeeves_protocol::RequestId,
        sink: &'a dyn EventOutlet,
    ) -> Pin<Box<dyn Future<Output = Result<(), ErrorObject>> + Send + 'a>>;
    /// Run one conversational turn to its first strategy boundary; returns the turn id.
    fn execute_conversation_turn<'a>(
        &'a self,
        params: TurnStartParams,
        sink: &'a dyn EventOutlet,
        turn: jeeves_harness::turn_entry::ConversationTurn<'a>,
        interaction_tool: Option<&'a jeeves_tools::Tool>,
    ) -> Pin<Box<dyn Future<Output = Result<String, ErrorObject>> + Send + 'a>>;
}

/// A reserved execution slot: the turn's cancellation token, and the guard that frees the slot.
pub struct DurableTurn<'a> {
    pub interrupt: Arc<jeeves_loop::Interrupt>,
    pub slot: Box<dyn Send + 'a>,
}

/// One answer to an approval question, as the owner or a channel identity gave it.
pub struct ApprovalAnswer<'a> {
    pub turn_id: &'a str,
    pub request_id: &'a str,
    pub approved: bool,
    pub remember: jeeves_protocol::RememberScope,
    /// The question version the answerer saw; `None` skips the staleness check.
    pub version: Option<i32>,
    pub actor: &'a str,
}
