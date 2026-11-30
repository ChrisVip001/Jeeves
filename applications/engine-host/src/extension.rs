//! The contract the JSON-RPC host mounts at boot.
use crate::host::AssistantHost;
use crate::workbench::{EventSink, Server, headless};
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

pub trait AssistantExtension<H: AssistantHost>: Send + Sync {
    fn start_completion_delivery(&self, _host: &H) {}

    fn flush_completions<'a>(&'a self, _host: &'a H) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }

    fn attach_scheduler(&self, _host: Box<dyn AssistantHost>) {}

    fn responsibility<'a>(
        &'a self,
        _host: &'a H,
        _method: &'a str,
        _params: Option<&'a Value>,
    ) -> BoxFuture<'a, Result<Option<Value>, ErrorObject>> {
        Box::pin(async { Ok(None) })
    }

    fn responsibility_worker(
        &self,
        _host: Box<dyn AssistantHost>,
        _sink: Box<dyn crate::host::EventOutlet>,
        _drain: watch::Receiver<bool>,
    ) -> JoinHandle<anyhow::Result<()>> {
        tokio::spawn(async { Ok(()) })
    }

    fn prepare_main_chat_tools(
        &self,
        _server: &Server,
        _tools: &mut ToolRegistry,
        _turn_id: &str,
        _message: &str,
        _channel_chat: bool,
    ) {
    }

    fn document_owns<'a>(
        &'a self,
        _server: &'a Server,
        _id: &'a str,
    ) -> BoxFuture<'a, anyhow::Result<bool>> {
        Box::pin(async { Ok(false) })
    }

    fn document_resume<'a>(
        &'a self,
        _server: &'a Server,
        _sink: &'a EventSink,
        _row: &'a TaskRow,
    ) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async { Ok(()) })
    }

    fn document_cancel<'a>(
        &'a self,
        _server: &'a Server,
        _sink: &'a EventSink,
        _row: &'a TaskRow,
    ) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async { Ok(()) })
    }

    fn document_activate_goal<'a>(
        &'a self,
        _server: &'a Server,
        _row: &'a TaskRow,
    ) -> BoxFuture<'a, anyhow::Result<bool>> {
        Box::pin(async { Ok(false) })
    }

    fn document_kick(&self, _server: &Server, _sink: &EventSink, _id: &str) {}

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
        _server: &'a Server,
        _row: &'a CheckpointRow,
        _id: &'a str,
        _input: Value,
    ) -> BoxFuture<'a, anyhow::Result<Option<String>>> {
        Box::pin(async { Ok(None) })
    }

    fn interaction_started<'a>(
        &'a self,
        server: &'a Server,
        sink: &'a EventSink,
        notification: TurnStartedNotification,
    ) -> BoxFuture<'a, Result<(), ErrorObject>> {
        Box::pin(headless::started(server, sink, notification))
    }

    fn interaction_started_tasks<'a>(
        &'a self,
        _server: &'a Server,
        _session_id: &'a str,
        _turn_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<String>, ErrorObject>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn submit_main<'a>(
        &'a self,
        server: &'a Server,
        params: TurnStartParams,
        id: RequestId,
        sink: &'a EventSink,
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
        server: &'a Server,
        sink: &'a EventSink,
    ) -> BoxFuture<'a, Result<SessionNewResponse, ErrorObject>> {
        Box::pin(headless::main_session(server, sink))
    }

    fn require_main(&self, session: Option<&str>) -> Result<&'static str, ErrorObject> {
        headless::require_main(session)
    }

    fn approvals_list<'a>(
        &'a self,
        server: &'a Server,
        session: &'a str,
    ) -> BoxFuture<'a, Result<ApprovalPendingResponse, ErrorObject>> {
        Box::pin(headless::approvals_list(server, session))
    }

    fn approvals_answer<'a>(
        &'a self,
        server: &'a Server,
        sink: &'a EventSink,
        params: &'a ApprovalRespondParams,
    ) -> BoxFuture<'a, Result<ApprovalRespondResponse, ErrorObject>> {
        Box::pin(headless::approvals_answer(server, sink, params))
    }
}

pub struct NoopAssistant;

impl AssistantExtension<Server> for NoopAssistant {}
