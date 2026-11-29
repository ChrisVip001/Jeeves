use crate::host::{AssistantHost, EventOutlet, PendingApprovalSnapshot};
use crate::workbench::{EventSink, Server};
use jeeves_config::Settings;
use jeeves_protocol::{AgentTaskView, ErrorObject};
use jeeves_provider::{Resolved, catalog::Catalog};
use jeeves_runtime::permissions::Policies;
use jeeves_state::{Artifacts, Episodes, Facts, Steps, Tasks, completions::Completions};
use jeeves_tools::{ToolCtx, ToolRegistry, approval::ApprovalBroker, notify::Notifier};
use sqlx::sqlite::SqlitePool;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use tokio::sync::Mutex as AsyncMutex;

impl AssistantHost for Server {
    fn clone_host(&self) -> Box<dyn AssistantHost> {
        Box::new(self.clone())
    }

    fn pool(&self) -> &SqlitePool {
        &self.engine.pool
    }

    fn tasks(&self) -> &Tasks {
        &self.engine.tasks
    }

    fn steps(&self) -> &Steps {
        &self.engine.steps
    }

    fn events(&self) -> &jeeves_state::Events {
        &self.engine.events
    }

    fn checkpoints(&self) -> &jeeves_state::Checkpoints {
        &self.engine.checkpoints
    }

    fn artifacts(&self) -> &Artifacts {
        &self.engine.artifacts
    }

    fn facts(&self) -> &Facts {
        &self.engine.facts
    }

    fn episodes(&self) -> &Episodes {
        &self.engine.episodes
    }

    fn grants(&self) -> &jeeves_state::Grants {
        &self.engine.grants
    }

    fn completions(&self) -> &Arc<Completions> {
        &self.engine.completions
    }

    fn completion_lock(&self) -> &Arc<AsyncMutex<()>> {
        &self.engine.completion_lock
    }

    fn catalog(&self) -> &Arc<Catalog> {
        &self.host.catalog
    }

    fn policies(&self) -> &Arc<Policies> {
        &self.host.permissions
    }

    fn tools(&self) -> &Arc<ToolRegistry> {
        &self.host.tools
    }

    fn settings(&self) -> Settings {
        self.settings()
    }

    fn resolved(&self) -> Option<Resolved> {
        self.resolved()
    }

    fn notifier(&self) -> Option<Arc<dyn Notifier>> {
        self.notifier()
    }

    fn session_write_lock(&self, key: &str) -> Arc<AsyncMutex<()>> {
        self.session_write_lock(key)
    }

    fn active_turn_ids(&self, session_id: &str) -> Vec<String> {
        self.active_turns(Some(session_id))
            .into_iter()
            .map(|row| row.0)
            .collect()
    }

    fn create_session<'a>(
        &'a self,
        session: &'a str,
        title: &'a str,
        cwd: Option<&'a str>,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        Box::pin(async move {
            self.engine
                .chat
                .create_session(session, Some(title), cwd)
                .await
                .map_err(|error| error.to_string())
        })
    }

    fn bind_task(&self, session: &str, owner: &str) -> Result<(), String> {
        self.host
            .permissions
            .bind_task(session, owner)
            .map_err(|error| error.to_string())
    }

    fn session_cwd<'a>(
        &'a self,
        session: &'a str,
    ) -> Pin<Box<dyn Future<Output = Option<PathBuf>> + Send + 'a>> {
        Box::pin(crate::workbench::turn::session_cwd(self, session))
    }

    fn home_capacity(&self) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>> {
        Box::pin(self.home_capacity())
    }

    fn resume_checkpoint<'a>(
        &'a self,
        row: jeeves_state::CheckpointRow,
        waiting: Option<crate::wake::Wake>,
    ) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async move {
            let (sink, _receiver) = EventSink::channel();
            crate::workbench::resume::resume_turn(self, &sink, row, waiting).await
        })
    }

    fn start_input(&self, cwd: Option<&Path>) -> Result<String, ErrorObject> {
        serde_json::to_string(&crate::workbench::turn::initial::StartInput::new(
            cwd, None, None,
        ))
        .map_err(|error| ErrorObject {
            code: jeeves_protocol::codes::INTERNAL_ERROR,
            message: error.to_string(),
            data: None,
        })
    }

    fn tool_ctx(
        &self,
        session_id: &str,
        cwd: Option<PathBuf>,
        approval: Option<Arc<dyn ApprovalBroker>>,
    ) -> ToolCtx {
        self.tool_ctx(session_id, cwd, approval)
    }

    fn responsibility_tools(&self, home: &Path) -> ToolRegistry {
        let settings = self.settings();
        let registered = crate::workbench::connector_settings::apply(home, &self.host.tools);
        jeeves_runtime::tools::enabled_tools(&registered, &settings)
    }

    fn approval_bridge(
        &self,
        turn_id: &str,
        sink: &dyn EventOutlet,
    ) -> Option<Arc<dyn ApprovalBroker>> {
        let sink = sink.as_any().downcast_ref::<EventSink>()?;
        self.approval_bridge_forced(turn_id, sink)
    }

    fn pending_approvals(&self) -> Vec<PendingApprovalSnapshot> {
        let pending = self
            .sessions
            .approvals
            .lock()
            .expect("the approvals lock should not be poisoned");
        let mut snapshots = Vec::new();
        for waiting in pending.values() {
            for entry in waiting.values() {
                let remaining = entry.remaining();
                if remaining.is_zero() {
                    continue;
                }
                let mut request = entry.request.clone();
                request.expires_in_ms =
                    crate::workbench::narrow(remaining.as_millis().min(i64::MAX as u128) as i64);
                snapshots.push(PendingApprovalSnapshot {
                    turn_id: entry.request.turn_id.clone(),
                    request,
                    remaining,
                });
            }
        }
        snapshots
    }

    fn clear_pending_approval(&self, key: &str) -> Vec<String> {
        let mut pending = self
            .sessions
            .approvals
            .lock()
            .expect("the approvals lock should not be poisoned");
        pending
            .remove(key)
            .map(|waiting| waiting.into_keys().collect())
            .unwrap_or_default()
    }

    fn execute_task_turn<'a>(
        &'a self,
        params: jeeves_protocol::TurnStartParams,
        sink: &'a dyn EventOutlet,
        row: &'a jeeves_state::dispatch::DispatchRow,
        owner: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), ErrorObject>> + Send + 'a>> {
        let sink = sink
            .as_any()
            .downcast_ref::<EventSink>()
            .expect("task turns require the Runtime event sink");
        Box::pin(async move {
            crate::workbench::turn::execute_turn(
                self,
                params,
                sink,
                crate::workbench::turn::Origin::Task(row, owner),
            )
            .await
            .map(|_| ())
        })
    }

    fn schedule_resume(&self, sink: &dyn EventOutlet, row: jeeves_state::CheckpointRow) {
        let sink = sink
            .as_any()
            .downcast_ref::<EventSink>()
            .expect("task resume requires the Runtime event sink");
        crate::workbench::resume::schedule_resume(self, sink, row);
    }

    fn task_view<'a>(
        &'a self,
        task: &'a jeeves_state::TaskRow,
    ) -> Pin<Box<dyn Future<Output = Result<AgentTaskView, ErrorObject>> + Send + 'a>> {
        Box::pin(crate::workbench::task::view(self, task))
    }

    fn flush_completion_notices(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(self.flush_completion_notices())
    }
}
