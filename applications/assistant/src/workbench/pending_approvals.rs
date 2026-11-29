//! A live snapshot, never reconstructed from approval audit history.
use crate::workbench::{Server, narrow, rpc_error::invalid};
use jeeves_protocol::{ApprovalPendingResponse, ErrorObject, PendingApprovalView};

pub async fn list(server: &Server, session: &str) -> Result<ApprovalPendingResponse, ErrorObject> {
    if server
        .engine
        .chat
        .session(session)
        .await
        .map_err(invalid)?
        .is_none()
    {
        return Err(invalid("Conversation no longer exists"));
    }
    let owner = server.host.permissions.owner(session).map_err(invalid)?;
    let mut owned = Vec::new();
    for (turn, execution, _) in server.active_turns(None) {
        if server.host.permissions.owner(&execution).map_err(invalid)? == owner {
            owned.push((turn, execution));
        }
    }
    let mut requests = Vec::new();
    {
        let pending = server
            .sessions
            .approvals
            .lock()
            .map_err(|_| invalid("Pending approvals unavailable"))?;
        for (turn, execution) in owned {
            if let Some(waiting) = pending.get(&turn) {
                for entry in waiting.values() {
                    if let Some(request) = entry.snapshot() {
                        requests.push((execution.clone(), request));
                    }
                }
            }
        }
    }
    let mut approvals = Vec::new();
    for (execution, request) in requests {
        let task = match server
            .engine
            .tasks
            .by_turn(&request.turn_id)
            .await
            .map_err(invalid)?
        {
            Some(task) => match crate::workbench::task::view(server, &task).await {
                Ok(view) => Some(view),
                Err(error) => {
                    eprintln!(
                        "(jeeves) optional task details for pending approval unavailable: {}",
                        error.message
                    );
                    None
                }
            },
            None => None,
        };
        approvals.push(PendingApprovalView {
            session_id: execution,
            owner_session_id: owner.clone(),
            restored: false,
            task,
            request,
        });
    }
    let leftovers: Vec<_> = server
        .sessions
        .restored_approvals
        .lock()
        .map_err(|_| invalid("Pending approvals unavailable"))?
        .clone();
    let now = chrono::Utc::now().timestamp();
    for row in leftovers {
        if row.expires_at <= now
            || server
                .host
                .permissions
                .owner(&row.session_id)
                .map_err(invalid)?
                != owner
        {
            continue;
        }
        approvals.push(PendingApprovalView {
            session_id: row.session_id,
            owner_session_id: owner.clone(),
            restored: true,
            task: None,
            request: jeeves_protocol::ApprovalRequestedNotification {
                turn_id: row.turn_id,
                request_id: row.request_id,
                tool: row.tool,
                args_preview: row.args_preview,
                reason: row.reason,
                expires_in_ms: narrow((row.expires_at - now).max(0) * 1000),
                version: row.version as i32,
            },
        });
    }
    approvals.extend(
        crate::workbench::task::document::pending(server, &owner)
            .await
            .map_err(invalid)?,
    );
    approvals.sort_by(|a, b| {
        a.request
            .turn_id
            .cmp(&b.request.turn_id)
            .then(a.request.request_id.cmp(&b.request.request_id))
    });
    Ok(ApprovalPendingResponse { approvals })
}

/// All owner decisions use the same executor selection and durable acknowledgement.
pub async fn answer(
    server: &Server,
    sink: &crate::workbench::EventSink,
    p: &jeeves_protocol::ApprovalRespondParams,
) -> Result<jeeves_protocol::ApprovalRespondResponse, ErrorObject> {
    let actor = p
        .actor
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or(crate::workbench::server::controls::OWNER);
    let run = server
        .engine
        .runs
        .for_turn(&p.turn_id)
        .await
        .map_err(crate::workbench::rpc_error::internal)?;
    let accepted = if let Some(run) =
        run.filter(|r| r.executor == jeeves_engine::lifecycle::TaskExecutor::ReviewedDocument)
    {
        crate::workbench::task::document::answer(server, sink, &run.task_id, p, actor)
            .await
            .map_err(invalid)?
    } else {
        server
            .answer_approval_checked(
                &p.turn_id,
                &p.request_id,
                p.approved,
                p.remember,
                p.version,
                actor,
            )
            .await
            .map_err(invalid)?
    };
    let answered_by = if accepted {
        None
    } else {
        server
            .engine
            .approval_log
            .decided(&p.turn_id, &p.request_id)
            .await
            .map_err(crate::workbench::rpc_error::internal)?
            .filter(|(outcome, _)| matches!(outcome.as_str(), "approved" | "denied"))
            .map(|(_, who)| who)
    };
    Ok(jeeves_protocol::ApprovalRespondResponse {
        accepted,
        answered_by,
    })
}
