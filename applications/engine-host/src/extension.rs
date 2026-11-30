//! The contract the JSON-RPC host mounts at boot.
use crate::headless;
use crate::host::{AssistantHost, EventOutlet};
use jeeves_protocol::{
    ApprovalPendingResponse, ApprovalRespondParams, ApprovalRespondResponse, ErrorObject,
    ReceiptApproval, RequestId, SessionNewResponse, TurnStartParams, TurnStartedNotification,
};
use jeeves_state::{CheckpointRow, TaskRow, completions::ReceiptApproval as StateReceiptApproval};
use jeeves_tools::ToolRegistry;
use serde_json::Value;
use std::future::Future;
use std::pin::Pin;
use tokio::sync::watch;
use tokio::task::JoinHandle;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Boot recovery and the background workers the product layer runs beside the host.
pub trait BackgroundExtension: Send + Sync {
    fn start_completion_delivery(&self, _host: &dyn AssistantHost) {}

    fn flush_completions<'a>(&'a self, _host: &'a dyn AssistantHost) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }

    fn attach_scheduler(&self, _host: Box<dyn AssistantHost>) {}

    /// Settle product state a previous process left half-finished. Runs once at boot, after the
    /// extension is mounted and before task restore. Returns the turn ids whose pending approval
    /// questions it deleted, so the host drops them from the restored set.
    fn recover_on_boot<'a>(
        &'a self,
        _pool: &'a sqlx::sqlite::SqlitePool,
    ) -> BoxFuture<'a, Vec<String>> {
        Box::pin(async { Vec::new() })
    }

    fn responsibility<'a>(
        &'a self,
        _host: &'a dyn AssistantHost,
        _method: &'a str,
        _params: Option<&'a Value>,
    ) -> BoxFuture<'a, Result<Option<Value>, ErrorObject>> {
        Box::pin(async { Ok(None) })
    }

    fn responsibility_worker(
        &self,
        _host: Box<dyn AssistantHost>,
        _sink: Box<dyn EventOutlet>,
        _drain: watch::Receiver<bool>,
    ) -> JoinHandle<anyhow::Result<()>> {
        tokio::spawn(async { Ok(()) })
    }
}

/// The main conversation: its session, turn entry, receipts and approval questions.
pub trait ConversationExtension: Send + Sync {
    fn prepare_main_chat_tools(
        &self,
        _server: &dyn AssistantHost,
        _tools: &mut ToolRegistry,
        _turn_id: &str,
        _message: &str,
        _channel_chat: bool,
    ) {
    }

    fn main_session_id(&self) -> &'static str {
        headless::MAIN_SESSION
    }

    fn task_tool_name(&self) -> &'static str {
        headless::task_tool::NAME
    }

    fn visible_instruction<'a>(&self, text: &'a str) -> &'a str {
        text
    }

    fn handoff_committed_result<'a>(
        &'a self,
        _server: &'a dyn AssistantHost,
        _row: &'a CheckpointRow,
        _id: &'a str,
        _input: Value,
    ) -> BoxFuture<'a, anyhow::Result<Option<String>>> {
        Box::pin(async { Ok(None) })
    }

    fn interaction_started<'a>(
        &'a self,
        server: &'a dyn AssistantHost,
        sink: &'a dyn EventOutlet,
        notification: TurnStartedNotification,
    ) -> BoxFuture<'a, Result<(), ErrorObject>> {
        Box::pin(headless::started(server, sink, notification))
    }

    fn interaction_started_tasks<'a>(
        &'a self,
        _server: &'a dyn AssistantHost,
        _session_id: &'a str,
        _turn_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<String>, ErrorObject>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn submit_main<'a>(
        &'a self,
        server: &'a dyn AssistantHost,
        params: TurnStartParams,
        id: RequestId,
        sink: &'a dyn EventOutlet,
    ) -> BoxFuture<'a, Result<(), ErrorObject>> {
        Box::pin(headless::submit_main(server, params, id, sink))
    }

    fn approval_decisions(
        &self,
        rows: Option<Vec<StateReceiptApproval>>,
    ) -> Option<Vec<ReceiptApproval>> {
        headless::approval_decisions(rows)
    }

    fn main_session<'a>(
        &'a self,
        server: &'a dyn AssistantHost,
        sink: &'a dyn EventOutlet,
    ) -> BoxFuture<'a, Result<SessionNewResponse, ErrorObject>> {
        Box::pin(headless::main_session(server, sink))
    }

    fn require_main(&self, session: Option<&str>) -> Result<&'static str, ErrorObject> {
        headless::require_main(session)
    }

    fn approvals_list<'a>(
        &'a self,
        server: &'a dyn AssistantHost,
        session: &'a str,
    ) -> BoxFuture<'a, Result<ApprovalPendingResponse, ErrorObject>> {
        Box::pin(headless::approvals_list(server, session))
    }

    fn approvals_answer<'a>(
        &'a self,
        server: &'a dyn AssistantHost,
        sink: &'a dyn EventOutlet,
        params: &'a ApprovalRespondParams,
    ) -> BoxFuture<'a, Result<ApprovalRespondResponse, ErrorObject>> {
        Box::pin(headless::approvals_answer(server, sink, params))
    }
}

/// Document-delivery tasks the product layer owns end to end.
pub trait DocumentExtension: Send + Sync {
    fn document_owns<'a>(
        &'a self,
        _server: &'a dyn AssistantHost,
        _id: &'a str,
    ) -> BoxFuture<'a, anyhow::Result<bool>> {
        Box::pin(async { Ok(false) })
    }

    fn document_resume<'a>(
        &'a self,
        _server: &'a dyn AssistantHost,
        _sink: &'a dyn EventOutlet,
        _row: &'a TaskRow,
    ) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async { Ok(()) })
    }

    fn document_cancel<'a>(
        &'a self,
        _server: &'a dyn AssistantHost,
        _sink: &'a dyn EventOutlet,
        _row: &'a TaskRow,
    ) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async { Ok(()) })
    }

    fn document_activate_goal<'a>(
        &'a self,
        _server: &'a dyn AssistantHost,
        _row: &'a TaskRow,
    ) -> BoxFuture<'a, anyhow::Result<bool>> {
        Box::pin(async { Ok(false) })
    }

    fn document_kick(&self, _server: &dyn AssistantHost, _sink: &dyn EventOutlet, _id: &str) {}
}

/// Research packs, evidence scopes and source checks.
pub trait EvidenceExtension: Send + Sync {
    fn resolve_evidence_scope<'a>(
        &'a self,
        _server: &'a dyn AssistantHost,
        _run_id: &'a str,
        _home: &'a std::path::Path,
        _tools: &'a ToolRegistry,
    ) -> BoxFuture<'a, Result<bool, ErrorObject>> {
        Box::pin(async { Ok(false) })
    }

    fn chat_pack(
        &self,
        _home: &std::path::Path,
        _message: &str,
    ) -> Option<std::sync::Arc<dyn jeeves_verification::capability::ChatProcedure>> {
        None
    }

    fn research_scope(&self) -> Option<&dyn jeeves_verification::capability::EvidenceScopeService> {
        None
    }

    fn source_check(&self) -> Option<jeeves_verification::verify::SourceCheckFn> {
        None
    }

    fn research_lookup(
        &self,
        _enabled: bool,
        _message: &str,
        _date: chrono::NaiveDate,
        _tools: &ToolRegistry,
    ) -> jeeves_harness::turn_execution::ResearchLookup {
        jeeves_harness::turn_execution::ResearchLookup {
            preflight: None,
            prompt: String::new(),
            answer: None,
        }
    }

    fn prepare_task_pack(
        &self,
        _requested: Option<&str>,
        _owner_command: Option<&str>,
        _has_reads: bool,
        _acceptance: &mut Vec<jeeves_protocol::AcceptanceView>,
    ) -> Result<Option<String>, ErrorObject> {
        Ok(None)
    }

    #[allow(clippy::too_many_arguments)]
    fn save_task_evidence_scope<'a>(
        &'a self,
        _conn: &'a mut sqlx::SqliteConnection,
        _task_id: &'a str,
        _instruction: &'a str,
        _evidence_reads: Option<&'a jeeves_protocol::EvidenceReads>,
        _acceptance_json: &'a str,
        _pack: Option<(&'a std::path::Path, &'a str)>,
        _registry: &'a ToolRegistry,
    ) -> BoxFuture<'a, Result<(), ErrorObject>> {
        Box::pin(async { Ok(()) })
    }
}

/// Everything the JSON-RPC host mounts at boot; implement the four parts to get it.
pub trait AssistantExtension:
    BackgroundExtension + ConversationExtension + DocumentExtension + EvidenceExtension
{
}

impl<T> AssistantExtension for T where
    T: BackgroundExtension + ConversationExtension + DocumentExtension + EvidenceExtension
{
}

pub struct NoopAssistant;

impl BackgroundExtension for NoopAssistant {}
impl ConversationExtension for NoopAssistant {}
impl DocumentExtension for NoopAssistant {}
impl EvidenceExtension for NoopAssistant {}
