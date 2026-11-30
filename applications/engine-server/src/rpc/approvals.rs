//! Approval questions: the audit log, the live answer and what a paired device sees.
use super::*;
#[cfg(not(feature = "assistant"))]
use jeeves_assistant::workbench::headless as pending_approvals;
#[cfg(feature = "assistant")]
use jeeves_assistant::workbench::pending_approvals;

pub(super) async fn route(
    server: &Server,
    method: &str,
    params: Option<&Value>,
    _request_id: &RequestId,
    sink: &EventSink,
) -> Result<Option<Outcome>, ErrorObject> {
    match method {
        methods::APPROVAL_NOTICE => respond(
            jeeves_assistant::workbench::hosts::devices::notice(server, parse(params, method)?)
                .await?,
        ),
        methods::APPROVAL_NOTICE_DECISION => respond(
            jeeves_assistant::workbench::hosts::devices::decision(server, parse(params, method)?)
                .await?,
        ),
        methods::APPROVAL_PUSH_KEY => respond(server.sessions.push.public_key()?),
        methods::APPROVAL_PUSH_SUBSCRIBE => respond(
            server
                .sessions
                .push
                .subscribe(parse(params, method)?)
                .await?,
        ),
        methods::APPROVAL_PENDING => {
            let p: jeeves_protocol::ApprovalPendingParams = parse(params, method)?;
            respond(pending_approvals::list(server, &p.session_id).await?)
        }
        methods::APPROVAL_LOG => {
            if let Some(value) = params
                && value.as_object().is_some_and(|o| !o.is_empty())
            {
                return Err(ErrorObject {
                    code: codes::INVALID_PARAMS,
                    message: format!("{method} takes no parameters"),
                    data: None,
                });
            }
            let _: ApprovalLogParams = ApprovalLogParams;
            respond(jeeves_assistant::workbench::models::approval_log(&server.engine).await)
        }

        methods::APPROVAL_RESPOND => {
            let p: ApprovalRespondParams = parse(params, method)?;
            respond(pending_approvals::answer(server, sink, &p).await?)
        }
        _ => return Ok(None),
    }
    .map(Some)
}
