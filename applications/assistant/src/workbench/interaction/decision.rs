//! Explicit human answers from the owner chat. Models have no approval tool.
use super::internal;
use crate::workbench::Server;
use jeeves_protocol::{ErrorObject, InteractionStartParams, RememberScope};

pub(super) async fn answer(
    server: &Server,
    sink: &crate::workbench::EventSink,
    p: &InteractionStartParams,
    answer: crate::Approval<'_>,
) -> Result<String, ErrorObject> {
    let crate::Approval {
        id,
        approved,
        version,
    } = answer;
    let pending = crate::workbench::pending_approvals::list(server, &p.session_id).await?;
    let request = pending
        .approvals
        .into_iter()
        .find(|entry| entry.request.request_id == id && entry.request.version == version);
    let target = if let Some(entry) = request {
        let turn = entry.request.turn_id;
        let task = jeeves_state::interactions::run_task_for_turn(
            &server.engine.pool,
            &turn,
            &p.session_id,
            p.task_id.as_deref(),
        )
        .await
        .map_err(internal)?;
        task.map(|task| (turn, task))
    } else {
        None
    };
    let Some((turn, task)) = target else {
        return Ok("此审批已过期或版本已变更。 Approval unavailable or superseded.".into());
    };
    let decision = crate::workbench::pending_approvals::answer(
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
