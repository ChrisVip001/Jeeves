//! The contract the JSON-RPC host mounts at boot.
use crate::completion_delivery;
use crate::delegation;
use crate::error::{internal, invalid};
use crate::host::{AssistantHost, EventOutlet};
use crate::interaction;
use crate::pending_approvals;
use crate::responsibility;
use crate::responsibility_rpc;
use crate::scheduler;
use crate::task_document;
use chrono::Utc;
use jeeves_engine_host::extension::{
    BackgroundExtension, BoxFuture, ConversationExtension, DocumentExtension, EvidenceExtension,
};
use jeeves_protocol::{
    ApprovalPendingResponse, ApprovalRespondParams, ApprovalRespondResponse, ErrorObject,
    ReceiptApproval, RequestId, ResponsibilityAmendParams, ResponsibilityContract,
    ResponsibilityDecision, ResponsibilityEvent, ResponsibilityReportsParams,
    ResponsibilitySetPausedParams, SessionNewResponse, TurnStartParams, TurnStartedNotification,
    codes, methods,
};
use jeeves_state::{CheckpointRow, TaskRow, completions::ReceiptApproval as StateReceiptApproval};
use jeeves_tools::ToolRegistry;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::watch;
use tokio::task::JoinHandle;

pub struct DefaultAssistant;

fn parse<T: DeserializeOwned>(params: Option<&Value>, method: &str) -> Result<T, ErrorObject> {
    let value = params.cloned().unwrap_or_else(|| serde_json::json!({}));
    serde_json::from_value(value).map_err(|error| ErrorObject {
        code: codes::INVALID_PARAMS,
        message: format!("{method} got bad parameters: {error}"),
        data: None,
    })
}

fn value<T: Serialize>(result: T) -> Result<Option<Value>, ErrorObject> {
    serde_json::to_value(result).map(Some).map_err(internal)
}

impl BackgroundExtension for DefaultAssistant {
    fn start_completion_delivery(&self, host: &dyn AssistantHost) {
        completion_delivery::start(
            host.completions(),
            host.notifier().as_ref(),
            host.completion_lock(),
            host.home(),
        );
    }

    fn flush_completions<'a>(&'a self, host: &'a dyn AssistantHost) -> BoxFuture<'a, ()> {
        Box::pin(completion_delivery::flush(host))
    }

    fn recover_on_boot<'a>(
        &'a self,
        pool: &'a sqlx::sqlite::SqlitePool,
    ) -> BoxFuture<'a, Vec<String>> {
        Box::pin(async move {
            match jeeves_state::responsibility_runs::recover(pool).await {
                Ok(keys) => {
                    for key in &keys {
                        eprintln!("(jeeves) responsibility {key} interrupted; review delivery");
                    }
                    keys
                }
                Err(error) => {
                    eprintln!(
                        "(jeeves) responsibility recovery incomplete; prior claims retained: {error}"
                    );
                    Vec::new()
                }
            }
        })
    }

    fn attach_scheduler(&self, host: Box<dyn AssistantHost>) {
        scheduler::attach_scheduler(host);
    }

    fn responsibility<'a>(
        &'a self,
        host: &'a dyn AssistantHost,
        method: &'a str,
        params: Option<&'a Value>,
    ) -> BoxFuture<'a, Result<Option<Value>, ErrorObject>> {
        Box::pin(async move {
            let now = Utc::now();
            match method {
                methods::RESPONSIBILITY_REPORTS => value(
                    responsibility::worker::reports(
                        host,
                        &parse::<ResponsibilityReportsParams>(params, method)?.id,
                    )
                    .await
                    .map_err(internal)?,
                ),
                methods::RESPONSIBILITY_PREPARE => value(responsibility::prepare(
                    parse::<ResponsibilityContract>(params, method)?,
                    now,
                )?),
                methods::RESPONSIBILITY_REVIEWS => {
                    value(responsibility::reviews::list(host).await?)
                }
                methods::RESPONSIBILITY_EVENT => value(
                    responsibility::events::admit(
                        host,
                        parse::<ResponsibilityEvent>(params, method)?,
                        now,
                    )
                    .await?,
                ),
                methods::RESPONSIBILITY_DECIDE => value(
                    responsibility::reviews::decide(
                        host,
                        parse::<ResponsibilityDecision>(params, method)?,
                    )
                    .await?,
                ),
                methods::RESPONSIBILITY_SAMPLE => value(
                    responsibility::sample(
                        host,
                        parse::<ResponsibilityContract>(params, method)?,
                        now,
                    )
                    .await?,
                ),
                methods::RESPONSIBILITY_AMEND => value(
                    responsibility::amend(
                        host,
                        parse::<ResponsibilityAmendParams>(params, method)?,
                        now,
                    )
                    .await?,
                ),
                methods::RESPONSIBILITY_REGISTER => value(
                    responsibility::register(
                        host,
                        parse::<ResponsibilityContract>(params, method)?,
                        now,
                    )
                    .await?,
                ),
                methods::RESPONSIBILITY_SET_PAUSED => value(
                    responsibility::set_paused(
                        host,
                        parse::<ResponsibilitySetPausedParams>(params, method)?,
                        now,
                    )
                    .await?,
                ),
                methods::RESPONSIBILITY_LIST => {
                    if params.is_some_and(|p| {
                        !(p.is_null() || p.as_object().is_some_and(|obj| obj.is_empty()))
                    }) {
                        return Err(invalid(format!("{method} takes no parameters")));
                    }
                    value(responsibility::list(host, now).await?)
                }
                _ => Ok(None),
            }
        })
    }

    fn responsibility_worker(
        &self,
        host: Box<dyn AssistantHost>,
        sink: Box<dyn EventOutlet>,
        drain: watch::Receiver<bool>,
    ) -> JoinHandle<anyhow::Result<()>> {
        tokio::spawn(async move { responsibility::worker::run(host, sink, drain).await })
    }
}

impl ConversationExtension for DefaultAssistant {
    fn prepare_main_chat_tools(
        &self,
        server: &dyn AssistantHost,
        tools: &mut ToolRegistry,
        turn_id: &str,
        message: &str,
        channel_chat: bool,
    ) {
        if !channel_chat {
            *tools = tools
                .clone()
                .without("schedule_job")
                .without("recurring_work");
            tools.register_exclusive_with_effect(
                responsibility_rpc::reviews::tool(
                    server.clone_host(),
                    turn_id.to_string(),
                    message.to_string(),
                ),
                jeeves_tools::ToolEffect::Draft,
            );
        }
    }

    fn main_session_id(&self) -> &'static str {
        interaction::MAIN_SESSION
    }

    fn task_tool_name(&self) -> &'static str {
        interaction::task_tool::NAME
    }

    fn visible_instruction<'a>(&self, text: &'a str) -> &'a str {
        delegation::visible_instruction(text)
    }

    fn handoff_committed_result<'a>(
        &'a self,
        server: &'a dyn AssistantHost,
        row: &'a CheckpointRow,
        id: &'a str,
        input: Value,
    ) -> BoxFuture<'a, anyhow::Result<Option<String>>> {
        Box::pin(
            async move { interaction::handoff::committed_result(server, row, id, &input).await },
        )
    }

    fn interaction_started<'a>(
        &'a self,
        server: &'a dyn AssistantHost,
        sink: &'a dyn EventOutlet,
        notification: TurnStartedNotification,
    ) -> BoxFuture<'a, Result<(), ErrorObject>> {
        Box::pin(interaction::receipt::started(server, sink, notification))
    }

    fn interaction_started_tasks<'a>(
        &'a self,
        server: &'a dyn AssistantHost,
        session_id: &'a str,
        turn_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<String>, ErrorObject>> {
        Box::pin(interaction::receipt::started_tasks(
            server, session_id, turn_id,
        ))
    }

    fn submit_main<'a>(
        &'a self,
        server: &'a dyn AssistantHost,
        params: TurnStartParams,
        id: RequestId,
        sink: &'a dyn EventOutlet,
    ) -> BoxFuture<'a, Result<(), ErrorObject>> {
        Box::pin(interaction::submit_main(server, params, id, sink))
    }

    fn approval_decisions(
        &self,
        rows: Option<Vec<StateReceiptApproval>>,
    ) -> Option<Vec<ReceiptApproval>> {
        completion_delivery::approval_decisions(rows)
    }

    fn main_session<'a>(
        &'a self,
        server: &'a dyn AssistantHost,
        sink: &'a dyn EventOutlet,
    ) -> BoxFuture<'a, Result<SessionNewResponse, ErrorObject>> {
        Box::pin(interaction::main_session(server, sink))
    }

    fn require_main(&self, session: Option<&str>) -> Result<&'static str, ErrorObject> {
        interaction::require_main(session)
    }

    fn approvals_list<'a>(
        &'a self,
        server: &'a dyn AssistantHost,
        session: &'a str,
    ) -> BoxFuture<'a, Result<ApprovalPendingResponse, ErrorObject>> {
        Box::pin(pending_approvals::list(server, session))
    }

    fn approvals_answer<'a>(
        &'a self,
        server: &'a dyn AssistantHost,
        sink: &'a dyn EventOutlet,
        params: &'a ApprovalRespondParams,
    ) -> BoxFuture<'a, Result<ApprovalRespondResponse, ErrorObject>> {
        Box::pin(pending_approvals::answer(server, sink, params))
    }
}

impl DocumentExtension for DefaultAssistant {
    fn document_owns<'a>(
        &'a self,
        server: &'a dyn AssistantHost,
        id: &'a str,
    ) -> BoxFuture<'a, anyhow::Result<bool>> {
        Box::pin(task_document::owns(server, id))
    }

    fn document_resume<'a>(
        &'a self,
        server: &'a dyn AssistantHost,
        sink: &'a dyn EventOutlet,
        row: &'a TaskRow,
    ) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(task_document::resume(server, sink, row))
    }

    fn document_cancel<'a>(
        &'a self,
        server: &'a dyn AssistantHost,
        sink: &'a dyn EventOutlet,
        row: &'a TaskRow,
    ) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(task_document::cancel(server, sink, row))
    }

    fn document_activate_goal<'a>(
        &'a self,
        server: &'a dyn AssistantHost,
        row: &'a TaskRow,
    ) -> BoxFuture<'a, anyhow::Result<bool>> {
        Box::pin(task_document::activate_goal(server, row))
    }

    fn document_kick(&self, server: &dyn AssistantHost, sink: &dyn EventOutlet, id: &str) {
        task_document::kick(server, sink, id);
    }
}

impl EvidenceExtension for DefaultAssistant {
    fn resolve_evidence_scope<'a>(
        &'a self,
        server: &'a dyn AssistantHost,
        run_id: &'a str,
        home: &'a std::path::Path,
        tools: &'a ToolRegistry,
    ) -> BoxFuture<'a, Result<bool, ErrorObject>> {
        Box::pin(async move {
            jeeves_research_pack::evidence_scope::resolve(server.pool(), run_id, home, tools)
                .await
                .map(|review| review.is_some())
                .map_err(internal)
        })
    }

    fn chat_pack(
        &self,
        home: &std::path::Path,
        message: &str,
    ) -> Option<std::sync::Arc<dyn jeeves_verification::capability::ChatProcedure>> {
        jeeves_research_pack::capability_pack::chat(home, message)
            .ok()
            .flatten()
            .map(|pack| {
                std::sync::Arc::new(pack)
                    as std::sync::Arc<dyn jeeves_verification::capability::ChatProcedure>
            })
    }

    fn research_scope(&self) -> Option<&dyn jeeves_verification::capability::EvidenceScopeService> {
        Some(&jeeves_research_pack::ResearchScopeService)
    }

    fn source_check(&self) -> Option<jeeves_verification::verify::SourceCheckFn> {
        Some(jeeves_research_pack::research::check)
    }

    fn research_lookup(
        &self,
        enabled: bool,
        message: &str,
        date: chrono::NaiveDate,
        tools: &ToolRegistry,
    ) -> jeeves_harness::turn_execution::ResearchLookup {
        let policy = jeeves_research_pack::lookup::select(enabled, message, date, tools);
        jeeves_harness::turn_execution::ResearchLookup {
            preflight: policy.preflight,
            prompt: policy.prompt.to_string(),
            answer: policy.answer,
        }
    }

    fn prepare_task_pack(
        &self,
        requested: Option<&str>,
        owner_command: Option<&str>,
        has_reads: bool,
        acceptance: &mut Vec<jeeves_protocol::AcceptanceView>,
    ) -> Result<Option<String>, ErrorObject> {
        let pack =
            jeeves_research_pack::capability_pack::select(requested, owner_command, has_reads)
                .map_err(|e| invalid(e.to_string()))?;
        jeeves_research_pack::capability_pack::require_checks(pack, acceptance);
        Ok(pack.map(str::to_string))
    }

    fn save_task_evidence_scope<'a>(
        &'a self,
        conn: &'a mut sqlx::SqliteConnection,
        task_id: &'a str,
        instruction: &'a str,
        evidence_reads: Option<&'a jeeves_protocol::EvidenceReads>,
        acceptance_json: &'a str,
        pack: Option<(&'a std::path::Path, &'a str)>,
        registry: &'a ToolRegistry,
    ) -> BoxFuture<'a, Result<(), ErrorObject>> {
        Box::pin(async move {
            jeeves_research_pack::evidence_scope::save(
                conn,
                task_id,
                instruction,
                evidence_reads,
                acceptance_json,
                pack,
                registry,
            )
            .await
            .map_err(|e| invalid(e.to_string()))
        })
    }
}
