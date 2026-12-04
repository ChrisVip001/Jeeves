//! Approval questions: the audit log, the live answer and what a paired device sees.
use super::*;

pub(super) async fn route(
    server: &Server,
    method: &str,
    params: Option<&Value>,
    sink: &dyn EventOutlet,
    extension: &dyn ConversationExtension,
) -> Result<Option<Outcome>, ErrorObject> {
    match method {
        methods::APPROVAL_NOTICE => {
            respond(crate::hosts::devices::notice(server, parse(params, method)?).await?)
        }
        methods::APPROVAL_NOTICE_DECISION => {
            respond(crate::hosts::devices::decision(server, parse(params, method)?).await?)
        }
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
            respond(extension.approvals_list(server, &p.session_id).await?)
        }
        methods::APPROVAL_LOG => {
            if let Some(value) = params
                && value.as_object().is_some_and(|o| !o.is_empty())
            {
                return Err(ErrorObject::new(
                    codes::INVALID_PARAMS,
                    format!("{method} takes no parameters"),
                ));
            }
            let _: ApprovalLogParams = ApprovalLogParams;
            respond(crate::models::approval_log(&server.engine).await)
        }

        methods::APPROVAL_RESPOND => {
            let p: ApprovalRespondParams = parse(params, method)?;
            respond(extension.approvals_answer(server, sink, &p).await?)
        }
        _ => return Ok(None),
    }
    .map(Some)
}
