use super::*;
use jeeves_protocol::{
    ApprovalRequestedNotification, ApprovalRespondParams, PendingApprovalView, RememberScope,
};

pub(super) async fn request(
    server: &Server,
    run: &Run,
) -> Result<Option<(ApprovalRequestedNotification, i32)>> {
    if run.phase != Phase::AwaitingApproval || !server.settings().write_enabled {
        return Ok(None);
    }
    let row: Option<(i32,i64,Option<String>)> = sqlx::query_as(
        "SELECT p.revision,d.offered_at,t.goal_condition FROM workbench_documents d JOIN agent_tasks t ON t.id=d.task_id
         JOIN session_permissions p ON p.session_id=t.session_id WHERE t.id=? AND t.status='running'
         AND t.current_turn_id=? AND d.revision=? AND d.closed=0 AND p.mode IN ('standard','fullAccess')",
    ).bind(&run.assignment.id).bind(&run.execution_id).bind(run.revision).fetch_optional(&server.pool).await?;
    let Some((policy, offered, goal)) = row else {
        return Ok(None);
    };
    let now = chrono::Utc::now().timestamp();
    let ttl = server.settings().approval_timeout_secs.max(1);
    let end = offered + ((now - offered).max(0) / ttl + 1) * ttl;
    let op = run.prepared()?;
    let mut reason =
        "交付此文档到事项工作区 / Deliver this exact document to the task workspace".to_string();
    let digest = match goal.as_deref() {
        Some(condition) => {
            reason.push_str(&format!(
                "\n请核对已确认的完成条件 / Check the confirmed goal: {condition}"
            ));
            jeeves_engine::workflow::digest(&["document-goal-review-v1", &op.digest(), condition])
        }
        None => op.digest(),
    };
    Ok(Some((
        ApprovalRequestedNotification {
            turn_id: run.execution_id.clone(),
            request_id: format!("ap-doc-{digest}-{policy}-{end}"),
            version: i32::try_from(run.revision)?,
            tool: "deliver_document".into(),
            args_preview: format!("{}\n\n{}", op.destination, op.body),
            reason,
            expires_in_ms: crate::narrow((end - now) * 1000),
        },
        policy,
    )))
}

pub(crate) async fn pending(server: &Server, owner: &str) -> Result<Vec<PendingApprovalView>> {
    let snapshots: Vec<String> = sqlx::query_scalar(
        "SELECT d.checkpoint FROM workbench_documents d JOIN agent_tasks t ON t.id=d.task_id
         WHERE t.session_id=? AND t.status='running' AND d.closed=0
         AND json_extract(d.checkpoint,'$.phase')='AwaitingApproval'",
    )
    .bind(owner)
    .fetch_all(&server.pool)
    .await?;
    let mut views = Vec::new();
    for json in snapshots {
        let run: Run = serde_json::from_str(&json)?;
        let Some(task) = server.tasks.get(&run.assignment.id).await? else {
            continue;
        };
        if settlement::check_proposal(&task, &run).is_ok()
            && let Some((request, _)) = request(server, &run).await?
        {
            views.push(PendingApprovalView {
                session_id: owner.into(),
                owner_session_id: owner.into(),
                restored: false,
                task: Some(
                    crate::task::view(server, &task)
                        .await
                        .map_err(|e| anyhow::anyhow!(e.message))?,
                ),
                request,
            });
        }
    }
    Ok(views)
}

pub(crate) async fn answer(
    server: &Server,
    sink: &EventSink,
    p: &ApprovalRespondParams,
    actor: &str,
) -> Result<bool> {
    ensure!(
        actor == crate::server::controls::OWNER && matches!(p.remember, RememberScope::Once),
        "Only a one-time workbench owner decision can authorize this delivery"
    );
    let id = p
        .turn_id
        .strip_prefix(PREFIX)
        .context("Invalid document turn")?;
    let lock = server.session_write_lock(&format!("task-control:{id}"));
    let _guard = lock.lock().await;
    if !owns(server, id).await? {
        return Ok(false);
    }
    let mut run = load(&server.pool, id).await?;
    let Some((expected, policy)) = request(server, &run).await? else {
        return Ok(false);
    };
    if expected.request_id != p.request_id || Some(expected.version) != p.version {
        return Ok(false);
    }
    let task = server.tasks.get(id).await?.context("missing task")?;
    settlement::check_proposal(&task, &run)?;
    let journal = Checkpoints {
        pool: &server.pool,
        decision: Some((policy, &expected.request_id)),
    };
    let token = run.prepared()?.digest();
    run.review(
        &journal,
        run.revision,
        &token,
        p.approved,
        chrono::Utc::now().timestamp() as u64,
        server.settings().approval_timeout_secs as u64,
    )
    .await?;
    kick(server, sink, id);
    Ok(true)
}

pub(super) struct ReviewedModel<'a> {
    pub model: &'a React,
    pub condition: Option<&'a str>,
}

impl jeeves_engine::workflow::Model for ReviewedModel<'_> {
    async fn decide(
        &self,
        goal: &str,
        source: Option<&str>,
        continuation: &[String],
    ) -> Result<jeeves_engine::workflow::Decision> {
        match self.condition {
            Some(condition) => {
                self.model
                    .decide(
                        &format!("{goal}\n\nOwner-confirmed completion condition:\n{condition}"),
                        source,
                        continuation,
                    )
                    .await
            }
            None => self.model.decide(goal, source, continuation).await,
        }
    }
}
