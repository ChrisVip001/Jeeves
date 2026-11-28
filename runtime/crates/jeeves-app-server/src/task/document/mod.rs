//! The owner workbench's single-source document task. Engine checkpoints own execution.
mod approval;
mod controls;
mod settlement;
pub(crate) use approval::{answer, pending};
pub(super) use controls::{activate_goal, cancel, resume};

use crate::{EventSink, Server};
use anyhow::{Context, Result, ensure};
use jeeves_engine::workflow::{Assignment, Driver, Journal, Phase, Run, Strategy};
use jeeves_engine_local::{LocalInbox, React};
use jeeves_protocol::{AcceptanceView, InteractionStartParams, ServerNotification};
use jeeves_state::TaskRow;
use sqlx::{SqliteConnection, SqlitePool};
use std::path::{Component, Path};

pub(crate) const PREFIX: &str = "document:";
#[derive(Clone, Copy, serde::Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Sources {
    UploadOnly,
    AdditionalContext,
}

pub(crate) struct Input {
    source: String,
    destination: String,
    inbox: String,
    profile: String,
    route: String,
}

pub(crate) async fn prepare(
    server: &Server,
    request: &InteractionStartParams,
    sources: Option<Sources>,
    checks: &[AcceptanceView],
    simple: bool,
) -> Result<Option<Input>> {
    if !simple
        || request.session_id != crate::interaction::MAIN_SESSION
        || sources == Some(Sources::AdditionalContext)
        || request.source.is_some()
        || request.cwd.is_some()
        || request
            .attachments
            .as_ref()
            .is_some_and(|items| !items.is_empty())
    {
        return Ok(None);
    }
    let attachments: Vec<_> = request
        .message
        .lines()
        .map_while(|line| {
            line.strip_prefix("（附件：")
                .and_then(|s| s.strip_suffix('）'))
                .or_else(|| {
                    line.strip_prefix("(attachment: ")
                        .and_then(|s| s.strip_suffix(')'))
                })
        })
        .collect();
    let [upload] = attachments.as_slice() else {
        return Ok(None);
    };
    let home = server.settings().home;
    let Some(relative) = Path::new(upload).strip_prefix(home.join("uploads")).ok() else {
        return Ok(None);
    };
    let [Component::Normal(day), Component::Normal(filename)] =
        relative.components().collect::<Vec<_>>()[..]
    else {
        return Ok(None);
    };
    if !day.to_string_lossy().bytes().all(|b| b.is_ascii_digit())
        || day.len() != 8
        || !filename.to_string_lossy().starts_with("file-")
        || !matches!(
            relative.extension().and_then(|s| s.to_str()),
            Some("md" | "txt")
        )
    {
        return Ok(None);
    }
    ensure!(
        sources.is_some(),
        "Specify documentInputs: uploadOnly for one reviewed Markdown or JSON output, additionalContext for other tasks or sources"
    );
    let checks = checks
        .iter()
        .map(jeeves_verification::verify::Acceptance::from_view)
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(anyhow::Error::msg)?;
    let contract = jeeves_document_pack::Contract::select(&checks)
        .context("Provide acceptance for the single requested Markdown or JSON output before delegating an uploadOnly task")?;
    let name = contract.destination;
    let models = jeeves_config::models::read_models(&home)?;
    let profile = jeeves_config::models::active_profile(&models)
        .filter(|profile| profile.origin == jeeves_config::models::ModelOrigin::Byok)
        .context("The reviewed document workflow requires a configured personal model profile")?;
    let source = super::files::read_upload(&home, day, filename)?;
    let permission = server
        .permission_view(&request.session_id)
        .await
        .map_err(|e| anyhow::anyhow!(e.message))?;
    ensure!(
        permission.write_enabled
            && matches!(
                permission.mode,
                Some(
                    jeeves_protocol::PermissionMode::Standard
                        | jeeves_protocol::PermissionMode::FullAccess
                )
            ),
        "Document delivery requires file writes and a writable owner session"
    );
    let profile = profile.id.clone();
    let route = React::open(&home, &profile)?.route;
    let dir = home.join("engine");
    jeeves_engine_local::prepare_directory(&dir)?;
    let inbox = LocalInbox::open(&dir, true).await?;
    Ok(Some(Input {
        source,
        destination: name.into(),
        profile,
        route,
        inbox: inbox.id,
    }))
}

impl Input {
    pub(crate) async fn admit(
        &self,
        conn: &mut SqliteConnection,
        id: &str,
        session: &str,
        goal: &str,
    ) -> Result<()> {
        let turn = format!("{PREFIX}{id}");
        let run = Run::new(
            turn.clone(),
            Assignment {
                id: id.into(),
                strategy: Strategy::React {
                    profile: self.profile.clone(),
                    route: self.route.clone(),
                    goal: goal.into(),
                },
                source: self.source.clone(),
                inbox: self.inbox.clone(),
                destination: self.destination.clone(),
            },
        )?;
        sqlx::query(
            "INSERT INTO workbench_documents(task_id,version,revision,checkpoint) VALUES(?,1,0,?)",
        )
        .bind(id)
        .bind(serde_json::to_string(&run)?)
        .execute(&mut *conn)
        .await?;
        sqlx::query("INSERT INTO task_runs(id,task_id,session_id,turn_id) VALUES(?,?,?,?)")
            .bind(&turn)
            .bind(id)
            .bind(session)
            .bind(&turn)
            .execute(&mut *conn)
            .await?;
        sqlx::query("UPDATE agent_tasks SET status='running',current_turn_id=? WHERE id=?")
            .bind(turn)
            .bind(id)
            .execute(&mut *conn)
            .await?;
        Ok(())
    }
}

struct Checkpoints<'a> {
    pool: &'a SqlitePool,
    decision: Option<(i32, &'a str)>,
}

impl Journal for Checkpoints<'_> {
    async fn save(&self, run: &Run, previous: i64) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        let approving = run.phase == Phase::Approved;
        let policy = self.decision.map(|(revision, _)| revision);
        let result = sqlx::query(
            "UPDATE workbench_documents SET revision=?, checkpoint=?,
                offered_at=CASE WHEN ? THEN unixepoch() ELSE offered_at END,
                grant_policy=CASE WHEN ? THEN ? ELSE grant_policy END
             WHERE task_id=? AND revision=? AND closed=0 AND version=1
             AND EXISTS(SELECT 1 FROM agent_tasks t WHERE t.id=workbench_documents.task_id
                        AND t.status='running' AND t.current_turn_id=?)
             AND (NOT ? OR EXISTS(SELECT 1 FROM session_permissions p JOIN agent_tasks t ON t.session_id=p.session_id
                        WHERE t.id=workbench_documents.task_id AND p.mode IN ('standard','fullAccess')
                        AND p.revision=CASE WHEN ? THEN ? ELSE grant_policy END))")
            .bind(run.revision).bind(serde_json::to_string(run)?)
            .bind(run.phase == Phase::AwaitingApproval).bind(approving).bind(policy)
            .bind(&run.assignment.id).bind(previous).bind(&run.execution_id)
            .bind(approving || run.phase == Phase::Dispatched).bind(approving).bind(policy)
            .execute(&mut *tx).await?;
        ensure!(
            result.rows_affected() == 1,
            "Document revision, task ownership or permission changed"
        );
        if let Some((_, request)) = self.decision {
            let decision = run.reviews.last().context("missing document review")?;
            sqlx::query("INSERT INTO approval_log(turn_id,request_id,tool,args_preview,reason,outcome,actor)
                         VALUES(?,?,'deliver_document',?,'Workbench document review',?,'owner')")
                .bind(&run.execution_id).bind(request).bind(&run.assignment.destination)
                .bind(if decision.allowed {"approved"} else {"denied"}).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

async fn load(pool: &SqlitePool, id: &str) -> Result<Run> {
    let (revision, json): (i64, String) = sqlx::query_as(
        "SELECT revision,checkpoint FROM workbench_documents WHERE task_id=? AND version=1 AND closed=0",
    ).bind(id).fetch_one(pool).await?;
    let run: Run = serde_json::from_str(&json)?;
    ensure!(
        run.revision == revision
            && run.assignment.id == id
            && run.execution_id == format!("{PREFIX}{id}"),
        "Invalid Engine checkpoint identity"
    );
    Ok(run)
}

pub(crate) async fn for_turn(server: &Server, turn: &str) -> Result<Option<String>> {
    Ok(sqlx::query_scalar("SELECT r.task_id FROM task_runs r JOIN workbench_documents d ON d.task_id=r.task_id WHERE r.turn_id=? AND r.id='document:'||d.task_id")
        .bind(turn).fetch_optional(&server.pool).await?)
}

pub(crate) async fn owns(server: &Server, id: &str) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM workbench_documents WHERE task_id=? AND closed=0)",
    )
    .bind(id)
    .fetch_one(&server.pool)
    .await?)
}

pub(crate) fn kick(server: &Server, sink: &EventSink, id: &str) {
    let (server, sink, id) = (server.clone(), sink.clone(), id.to_owned());
    tokio::spawn(async move {
        let lock = server.session_write_lock(&format!("document-worker:{id}"));
        let _worker = lock.lock().await;
        if let Err(error) = drive(&server, &sink, &id).await {
            eprintln!("(jeeves) document {id} stopped: {error}");
            let _ = attention(&server, &sink, &id, &error.to_string())
                .await
                .inspect_err(|e| eprintln!("(jeeves) document status: {e}"));
        }
    });
}

pub(crate) async fn recover(server: &Server, sink: &EventSink) {
    let pending = sqlx::query_scalar::<_, String>(
        "SELECT d.task_id FROM workbench_documents d JOIN agent_tasks t ON t.id=d.task_id
         WHERE d.closed=0 AND t.status='running'",
    )
    .fetch_all(&server.pool)
    .await;
    match pending {
        Ok(ids) => {
            for id in ids {
                kick(server, sink, &id)
            }
        }
        Err(error) => eprintln!("(jeeves) document recovery failed: {error}"),
    }
}

async fn attention(server: &Server, sink: &EventSink, id: &str, reason: &str) -> Result<()> {
    sqlx::query("UPDATE agent_tasks SET status='needs_attention',last_stop_reason=?,suspend_reason=?,updated_at=datetime('now')
                 WHERE id=? AND status='running' AND EXISTS(SELECT 1 FROM workbench_documents WHERE task_id=agent_tasks.id AND closed=0)")
        .bind(reason).bind(reason).bind(id).execute(&server.pool).await?;
    changed(server, sink, id).await
}

async fn changed(server: &Server, sink: &EventSink, id: &str) -> Result<()> {
    if let Some(task) = server.tasks.get(id).await? {
        super::notify(sink, &task, task.last_stop_reason.as_deref());
    }
    Ok(())
}

async fn drive(server: &Server, sink: &EventSink, id: &str) -> Result<()> {
    let control = server.session_write_lock(&format!("task-control:{id}"));
    let held = control.lock().await;
    if !owns(server, id).await? {
        return Ok(());
    }
    let task = server
        .tasks
        .get(id)
        .await?
        .context("missing document task")?;
    if task.status != jeeves_state::TaskStatus::Running {
        return Ok(());
    }
    let mut run = load(&server.pool, id).await?;
    let home = server.settings().home;
    let inbox = LocalInbox::open(&home.join("engine"), false).await?;
    ensure!(
        run.assignment.inbox == inbox.id,
        "Document receiver identity changed"
    );
    let journal = Checkpoints {
        pool: &server.pool,
        decision: None,
    };
    if run.phase == Phase::Approved {
        ensure!(
            server.settings().write_enabled,
            "File writes disabled; resume after enabling them"
        );
    }
    let clock = || Ok(chrono::Utc::now().timestamp() as u64);
    let _control = if let (Phase::Ready, Strategy::React { profile, .. }) =
        (&run.phase, &run.assignment.strategy)
    {
        drop(held);
        let turn = run.execution_id.clone();
        let (interrupt, _) = server
            .reserve_durable_turn(&turn, &turn)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let slot = crate::turn::TurnGuard {
            server,
            turn_id: turn.clone(),
            session_id: turn.clone(),
        };
        server.home_capacity().await.map_err(anyhow::Error::msg)?;
        let model = React::open(&home, profile)?.wrap_provider(|route| {
            crate::turn::meter::for_owner(
                &server.pool,
                route,
                crate::interaction::MAIN_SESSION,
                &turn,
                Some(id),
                Some(&turn),
                "execution",
            )
            .client
        });
        let reviewed = approval::ReviewedModel {
            model: &model,
            condition: task.goal_condition.as_deref(),
        };
        let driver = Some(Driver::ReAct {
            model: &reviewed,
            route: &model.route,
        });
        tokio::select! {
            result = run.drive(&journal, &inbox, driver, clock) => result?,
            () = interrupt.wait() => anyhow::bail!("Document interrupted; resume to authorize continuation"),
        }
        drop(slot);
        control.lock().await
    } else {
        run.drive(&journal, &inbox, None::<Driver<'_, React>>, clock)
            .await?;
        held
    };
    if !server
        .tasks
        .get(id)
        .await?
        .is_some_and(|t| t.status == jeeves_state::TaskStatus::Running)
    {
        return Ok(());
    }
    match &run.phase {
        Phase::AwaitingApproval => {
            settlement::check_proposal(&task, &run)?;
            if let Some((request, _)) = approval::request(server, &run).await? {
                sink.notification(ServerNotification::ApprovalRequested(request));
            }
        }
        Phase::ModelPending => anyhow::bail!(
            "Interrupted model attempt; resume explicitly to authorize another request"
        ),
        Phase::Delivered(receipt) => {
            settlement::finish(server, &task, &run, &inbox, receipt).await?
        }
        Phase::Denied => settlement::deny(server, &task, &run).await?,
        _ => {}
    }
    changed(server, sink, id).await
}
