use crate::host::{
    ApprovalAnswer, AssistantHost, DurableTurn, EventOutlet, PendingApprovalSnapshot,
};
use crate::{EventSink, Server};
use jeeves_config::Settings;
use jeeves_protocol::{
    AgentTaskView, ApprovalRequestedNotification, ErrorObject, SessionPermissionResponse,
    SessionPermissionSetParams, TaskActionParams, TaskCreateParams, TaskEnvelope, TurnStartParams,
};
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

    fn home(&self) -> std::path::PathBuf {
        Server::home(self)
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
        Box::pin(crate::turn::session_cwd(self, session))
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
            crate::resume::resume_turn(self, &sink, row, waiting).await
        })
    }

    fn start_input(&self, cwd: Option<&Path>) -> Result<String, ErrorObject> {
        serde_json::to_string(&crate::turn::initial::StartInput::new(cwd, None, None)).map_err(
            |error| ErrorObject {
                code: jeeves_protocol::codes::INTERNAL_ERROR,
                message: error.to_string(),
                data: None,
            },
        )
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
        let registered = crate::connector_settings::apply(home, &self.host.tools);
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
        self.sessions
            .approvals
            .snapshots()
            .into_iter()
            .map(|(request, remaining)| PendingApprovalSnapshot {
                turn_id: request.turn_id.clone(),
                request,
                remaining,
            })
            .collect()
    }

    fn clear_pending_approval(&self, key: &str) -> Vec<String> {
        self.sessions.approvals.drop_turn(key)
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
            crate::turn::execute_turn(self, params, sink, crate::turn::Origin::Task(row, owner))
                .await
                .map(|_| ())
        })
    }

    fn schedule_resume(&self, sink: &dyn EventOutlet, row: jeeves_state::CheckpointRow) {
        let sink = sink
            .as_any()
            .downcast_ref::<EventSink>()
            .expect("task resume requires the Runtime event sink");
        crate::resume::schedule_resume(self, sink, row);
    }

    fn task_view<'a>(
        &'a self,
        task: &'a jeeves_state::TaskRow,
    ) -> Pin<Box<dyn Future<Output = Result<AgentTaskView, ErrorObject>> + Send + 'a>> {
        Box::pin(crate::task::view(self, task))
    }

    fn flush_completion_notices(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(self.flush_completion_notices())
    }

    fn runs(&self) -> &jeeves_state::Runs {
        &self.engine.runs
    }

    fn approval_log(&self) -> &jeeves_state::Approvals {
        &self.engine.approval_log
    }

    fn active_turns(&self, session: Option<&str>) -> Vec<(String, String, String)> {
        Server::active_turns(self, session)
    }

    fn interrupt_turn(&self, turn_id: &str) -> bool {
        Server::interrupt_turn(self, turn_id)
    }

    fn withdraw_superseded_sends(&self, turn_id: &str) {
        Server::withdraw_superseded_sends(self, turn_id);
    }

    fn approval_requests_for(
        &self,
        turns: &[(String, String)],
    ) -> Vec<(String, ApprovalRequestedNotification)> {
        self.sessions.approvals.requests_for(turns)
    }

    fn restored_approvals(&self) -> Vec<jeeves_state::grants::PendingRow> {
        self.sessions.approvals.restored_rows()
    }

    fn answer_approval<'a>(
        &'a self,
        a: ApprovalAnswer<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<bool, String>> + Send + 'a>> {
        Box::pin(self.answer_approval_checked(
            a.turn_id,
            a.request_id,
            a.approved,
            a.remember,
            a.version,
            a.actor,
        ))
    }

    fn publish_task_state<'a>(
        &'a self,
        sink: &'a dyn EventOutlet,
        row: &'a jeeves_state::TaskRow,
        reason: Option<&'a str>,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(crate::task::publish_state(self, sink, row, reason))
    }

    fn cancel_task<'a>(
        &'a self,
        sink: &'a dyn EventOutlet,
        params: TaskActionParams,
    ) -> Pin<Box<dyn Future<Output = Result<TaskEnvelope, ErrorObject>> + Send + 'a>> {
        let sink = runtime_sink(sink).expect("task control requires the Runtime event sink");
        Box::pin(crate::task::cancel(self, sink, params))
    }

    fn create_task<'a>(
        &'a self,
        params: TaskCreateParams,
        handoff: Option<&'a dyn crate::task::HandoffCommit>,
    ) -> Pin<Box<dyn Future<Output = Result<TaskEnvelope, ErrorObject>> + Send + 'a>> {
        Box::pin(crate::task::create_with_handoff(self, params, handoff))
    }

    fn kick_dispatch(&self, sink: &dyn EventOutlet) {
        crate::task_dispatch::kick(Box::new(self.clone()), sink.clone_box());
    }

    fn chat(&self) -> &jeeves_state::Chat {
        &self.engine.chat
    }

    fn ledger(&self) -> &jeeves_state::Ledger {
        &self.engine.ledger
    }

    fn permission_view<'a>(
        &'a self,
        session: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<SessionPermissionResponse, ErrorObject>> + Send + 'a>>
    {
        Box::pin(Server::permission_view(self, session))
    }

    fn set_permission<'a>(
        &'a self,
        params: SessionPermissionSetParams,
        sink: &'a dyn EventOutlet,
    ) -> Pin<Box<dyn Future<Output = Result<SessionPermissionResponse, ErrorObject>> + Send + 'a>>
    {
        Box::pin(Server::set_permission(self, params, sink))
    }

    fn reserve_durable_turn<'a>(
        &'a self,
        turn_id: &'a str,
        session_id: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<DurableTurn<'a>, String>> + Send + 'a>> {
        Box::pin(async move {
            let (interrupt, _) = Server::reserve_durable_turn(self, turn_id, session_id)
                .await
                .map_err(|error| error.to_string())?;
            let slot = crate::turn::TurnGuard {
                host: self,
                turn_id: turn_id.to_string(),
                session_id: session_id.to_string(),
            };
            Ok(DurableTurn {
                interrupt,
                slot: Box::new(slot),
            })
        })
    }

    fn execute_conversation_turn<'a>(
        &'a self,
        params: TurnStartParams,
        sink: &'a dyn EventOutlet,
        turn: jeeves_harness::turn_entry::ConversationTurn<'a>,
        interaction_tool: Option<&'a jeeves_tools::Tool>,
    ) -> Pin<Box<dyn Future<Output = Result<String, ErrorObject>> + Send + 'a>> {
        let sink = runtime_sink(sink).expect("conversation turns require the Runtime event sink");
        Box::pin(async move {
            crate::turn::execute_turn(
                self,
                params,
                sink,
                crate::turn::Origin::Conversation(turn, interaction_tool),
            )
            .await
            .map(|outcome| outcome.turn_id)
        })
    }

    fn run_direct_turn<'a>(
        &'a self,
        params: TurnStartParams,
        id: jeeves_protocol::RequestId,
        sink: &'a dyn EventOutlet,
    ) -> Pin<Box<dyn Future<Output = Result<(), ErrorObject>> + Send + 'a>> {
        let sink = runtime_sink(sink).expect("direct turns require the Runtime event sink");
        Box::pin(crate::turn::run_turn(self, params, id, sink))
    }
}

/// The Runtime's own sink behind a product-facing outlet; turns and task control need it.
fn runtime_sink(sink: &dyn EventOutlet) -> Option<&EventSink> {
    sink.as_any().downcast_ref::<EventSink>()
}
