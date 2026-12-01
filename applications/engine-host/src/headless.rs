use crate::host::{AssistantHost, EventOutlet};
use jeeves_protocol::{
    ApprovalPendingResponse, ApprovalRespondParams, ApprovalRespondResponse, BudgetView,
    ErrorObject, InteractionStartParams, PermissionMode, ReceiptApproval, RequestId,
    ServerNotification, SessionNewResponse, SessionPermissionSetParams, TurnStartParams,
    TurnStartedNotification, codes,
};
use serde_json::Value;

pub const MAIN_SESSION: &str = "jeeves-main";
pub const TASK_TOOL: &str = "task";

pub mod task_tool {
    pub const NAME: &str = "task";
}

pub mod document {
    pub async fn owns(_server: &dyn crate::host::AssistantHost, _id: &str) -> anyhow::Result<bool> {
        Ok(false)
    }

    pub async fn resume(
        _server: &dyn crate::host::AssistantHost,
        _sink: &dyn crate::host::EventOutlet,
        _task: &jeeves_state::TaskRow,
    ) -> anyhow::Result<()> {
        anyhow::bail!("Document delivery requires the assistant extension")
    }

    pub async fn cancel(
        _server: &dyn crate::host::AssistantHost,
        _sink: &dyn crate::host::EventOutlet,
        _task: &jeeves_state::TaskRow,
    ) -> anyhow::Result<()> {
        anyhow::bail!("Document delivery requires the assistant extension")
    }

    pub async fn activate_goal(
        _server: &dyn crate::host::AssistantHost,
        _task: &jeeves_state::TaskRow,
    ) -> anyhow::Result<bool> {
        Ok(false)
    }
}

pub fn invalid(message: impl ToString) -> ErrorObject {
    ErrorObject {
        code: codes::INVALID_PARAMS,
        message: message.to_string(),
        data: None,
    }
}

pub fn internal(error: impl std::fmt::Display) -> ErrorObject {
    ErrorObject {
        code: codes::INTERNAL_ERROR,
        message: error.to_string(),
        data: None,
    }
}

pub async fn acknowledge_schedule(
    _server: &dyn AssistantHost,
    _name: &str,
) -> anyhow::Result<Option<String>> {
    anyhow::bail!("Schedule acknowledgement requires the assistant extension")
}

pub fn narrow(value: i64) -> i32 {
    value.clamp(0, i32::MAX as i64) as i32
}

pub fn normalise_budget(budget: Option<&BudgetView>) -> Result<String, ErrorObject> {
    let Some(budget) = budget else {
        return Ok("{}".to_string());
    };
    for (name, value) in [
        ("wallMs", budget.wall_ms),
        ("tokens", budget.tokens),
        ("tools", budget.tools),
    ] {
        if let Some(value) = value
            && value <= 0
        {
            return Err(invalid(format!(
                "budget {name} must be greater than 0 (got {value})"
            )));
        }
    }
    serde_json::to_string(budget)
        .map_err(|e| invalid(format!("the budget could not be written as JSON: {e}")))
}

pub fn approval_decisions(
    rows: Option<Vec<jeeves_state::completions::ReceiptApproval>>,
) -> Option<Vec<ReceiptApproval>> {
    rows.map(|rows| {
        rows.into_iter()
            .map(|row| ReceiptApproval {
                request_id: row.request_id,
                tool: row.tool,
                outcome: row.outcome,
            })
            .collect()
    })
}

pub async fn flush_completions<H: ?Sized>(_host: &H) {}

pub mod handoff {
    pub struct Assignment<'a> {
        pub instruction: &'a str,
    }

    impl Assignment<'_> {
        pub async fn commit(
            &self,
            _conn: &mut sqlx::SqliteConnection,
            _id: &str,
        ) -> anyhow::Result<()> {
            Ok(())
        }
    }

    pub use super::committed_result;
}

pub mod receipt {
    pub use super::{started, started_tasks};
}

pub fn visible_instruction(text: &str) -> &str {
    text
}

pub fn require_main(session: Option<&str>) -> Result<&'static str, ErrorObject> {
    match session.map(str::trim) {
        None | Some("" | MAIN_SESSION) => Ok(MAIN_SESSION),
        _ => Err(invalid("Jeeves has one conversation. Use session/main.")),
    }
}

pub async fn main_session(
    server: &dyn AssistantHost,
    sink: &dyn EventOutlet,
) -> Result<SessionNewResponse, ErrorObject> {
    let lock = server.session_write_lock("main-session-init");
    let _guard = lock.lock().await;
    let existed = server
        .chat()
        .session(MAIN_SESSION)
        .await
        .map_err(invalid)?
        .is_some();
    server
        .chat()
        .create_session(MAIN_SESSION, Some("Jeeves"), None)
        .await
        .map_err(invalid)?;
    if !existed {
        server
            .set_permission(
                SessionPermissionSetParams {
                    session_id: MAIN_SESSION.into(),
                    mode: PermissionMode::Standard,
                    expected_revision: 0,
                    confirm_full_access: false,
                },
                sink,
            )
            .await?;
    }
    Ok(SessionNewResponse {
        session_id: MAIN_SESSION.into(),
    })
}

pub use approvals_answer as answer;
pub use approvals_list as list;
pub async fn approvals_list(
    _server: &dyn AssistantHost,
    _session: &str,
) -> Result<ApprovalPendingResponse, ErrorObject> {
    Ok(ApprovalPendingResponse {
        approvals: Vec::new(),
    })
}

pub async fn approvals_answer(
    _server: &dyn AssistantHost,
    _sink: &dyn EventOutlet,
    _params: &ApprovalRespondParams,
) -> Result<ApprovalRespondResponse, ErrorObject> {
    Err(invalid("Approval routing requires the assistant extension"))
}

pub async fn started(
    _server: &dyn AssistantHost,
    sink: &dyn EventOutlet,
    started: TurnStartedNotification,
) -> Result<(), ErrorObject> {
    sink.notification(ServerNotification::TurnStarted(started));
    Ok(())
}

pub async fn started_tasks(
    _server: &dyn AssistantHost,
    _session: &str,
    _turn: &str,
) -> Result<Vec<String>, ErrorObject> {
    Ok(Vec::new())
}

pub async fn committed_result(
    _server: &dyn AssistantHost,
    _row: &jeeves_state::CheckpointRow,
    _call: &str,
    _input: &Value,
) -> anyhow::Result<Option<String>> {
    Ok(None)
}

pub async fn turn_start(
    server: &dyn AssistantHost,
    params: TurnStartParams,
    id: RequestId,
    sink: &dyn EventOutlet,
) -> Result<(), ErrorObject> {
    server.run_direct_turn(params, id, sink).await
}

pub use interaction_start as start;
pub use turn_start as submit_main;
pub async fn interaction_start(
    _server: &dyn AssistantHost,
    _params: InteractionStartParams,
    _id: RequestId,
    _sink: &dyn EventOutlet,
) -> Result<(), ErrorObject> {
    Err(invalid(
        "Main-chat interaction requires the assistant extension",
    ))
}
