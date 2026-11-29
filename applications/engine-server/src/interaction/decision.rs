//! Explicit human answers from the owner chat. Models have no approval tool.
use super::internal;
use crate::Server;
use jeeves_protocol::{ErrorObject, InteractionStartParams, RememberScope};

pub(super) async fn answer(
    server: &Server,
    sink: &crate::EventSink,
    p: &InteractionStartParams,
    answer: jeeves_assistant::Approval<'_>,
) -> Result<String, ErrorObject> {
    let jeeves_assistant::Approval {
        id,
        approved,
        version,
    } = answer;
    let pending = crate::pending_approvals::list(server, &p.session_id).await?;
    let request = pending
        .approvals
        .into_iter()
        .find(|entry| entry.request.request_id == id && entry.request.version == version);
    let target = if let Some(entry) = request {
        let turn = entry.request.turn_id;
        let task:Option<String> = sqlx::query_scalar("SELECT r.task_id FROM task_runs r JOIN agent_tasks t ON t.id=r.task_id WHERE r.turn_id=? AND t.session_id=? AND (? IS NULL OR t.id=?)")
            .bind(&turn).bind(&p.session_id).bind(&p.task_id).bind(&p.task_id).fetch_optional(&server.engine.pool).await.map_err(internal)?;
        task.map(|task| (turn, task))
    } else {
        None
    };
    let Some((turn, task)) = target else {
        return Ok("此审批已过期或版本已变更。 Approval unavailable or superseded.".into());
    };
    let decision = crate::pending_approvals::answer(
        server,
        sink,
        &jeeves_protocol::ApprovalRespondParams {
            turn_id: turn,
            request_id: id.into(),
            approved,
            remember: RememberScope::Once,
            version: Some(version),
            actor: None,
        },
    )
    .await?;
    Ok(if decision.accepted {
        format!(
            "{} · {task} · {id} v{version}",
            if approved {
                "已批准本次操作 / Approved once"
            } else {
                "已拒绝 / Denied"
            }
        )
    } else {
        "此审批已结束。 Approval already closed.".into()
    })
}
