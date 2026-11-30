//! Narrow capabilities the product layer may use from a JSON-RPC host.
use jeeves_config::Settings;
use jeeves_protocol::{AgentTaskView, ApprovalRequestedNotification, ErrorObject, TurnStartParams};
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
}
