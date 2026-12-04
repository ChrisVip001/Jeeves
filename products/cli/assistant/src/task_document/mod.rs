//! The owner workbench's single-source document task. Engine checkpoints own execution.
mod approval;
mod controls;
mod graph;
mod settlement;
pub use approval::{answer, pending};
pub(super) use controls::{activate_goal, cancel, resume};

use crate::host::{AssistantHost, EventOutlet};
use anyhow::{Context, Result, ensure};
use jeeves_engine_local::{LocalInbox, React};
use jeeves_kernel::workflow::{Assignment, Driver, Journal, Phase, Run, Strategy};
use jeeves_protocol::{AcceptanceView, InteractionStartParams, ServerNotification};
use jeeves_state::TaskRow;
use sqlx::{SqliteConnection, SqlitePool};
use std::path::{Component, Path};

pub const PREFIX: &str = "document:";
#[derive(Clone, Copy, serde::Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum Sources {
    UploadOnly,
    AdditionalContext,
}

pub struct Input {
    graph: jeeves_kernel::workflow::DeliveryGraph,
    source: String,
    destination: String,
    inbox: String,
    profile: String,
    route: String,
}

pub async fn prepare(
    server: &dyn AssistantHost,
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
    let home = server.home();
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
        .map(jeeves_verify::verify::Acceptance::from_view)
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(anyhow::Error::msg)?;
    let contract = jeeves_personal_ops::document_contract::Contract::select(&checks)
        .context("Provide acceptance for the single requested Markdown or JSON output before delegating an uploadOnly task")?;
    let name = contract.destination;
    let models = jeeves_config::models::read_models(&home)?;
    let profile = jeeves_config::models::active_profile(&models)
        .filter(|profile| profile.origin == jeeves_config::models::ModelOrigin::Byok)
        .context("The reviewed document workflow requires a configured personal model profile")?;
    let source = crate::workbench::task::files::read_upload(&home, day, filename)?;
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
        graph: graph::bind(&jeeves_config::profile::LoadedProfile::personal(&home)?)?,
        source,
        destination: name.into(),
        profile,
        route,
        inbox: inbox.id,
    }))
}

impl Input {
    pub async fn admit(
        &self,
        conn: &mut SqliteConnection,
        id: &str,
        session: &str,
        goal: &str,
    ) -> Result<()> {
        let turn = format!("{PREFIX}{id}");
        let mut run = Run::new(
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
        run.graph = Some(self.graph.clone());
        jeeves_state::workbench::insert_document(conn, id, &serde_json::to_string(&run)?).await?;
        jeeves_state::admission::TaskRunAdmission {
            task_id: id,
            session_id: session,
            turn_id: &turn,
            run_id: &turn,
            expected_status: jeeves_state::TaskStatus::Pending,
            lease_owner: None,
            notify_requested: false,
            notify_target: None,
        }
        .admit_on(
            conn,
            jeeves_kernel::lifecycle::TaskExecutor::ReviewedDocument,
        )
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
        let result = jeeves_state::workbench::save_revision(
            &mut tx,
            &jeeves_state::workbench::Revision {
                run: &serde_json::to_string(run)?,
                revision: run.revision,
                awaiting: run.phase == Phase::AwaitingApproval,
                approving,
                policy,
                task: &run.assignment.id,
                previous,
                turn: &run.execution_id,
                needs_permission: approving || run.phase == Phase::Dispatched,
            },
        )
        .await?;
        ensure!(
            result,
            "Document revision, task ownership or permission changed"
        );
        if let Some((_, request)) = self.decision {
            let decision = run.reviews.last().context("missing document review")?;
            jeeves_state::workbench::log_approval(
                &mut tx,
                &run.execution_id,
                request,
                &run.assignment.destination,
                if decision.allowed {
                    "approved"
                } else {
                    "denied"
                },
            )
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

async fn load(pool: &SqlitePool, id: &str) -> Result<Run> {
    let (revision, json) = jeeves_state::workbench::load(pool, id)
        .await?
        .context("Reviewed document checkpoint unavailable; reconcile before continuing")?;
    let run: Run = serde_json::from_str(&json)?;
    ensure!(
        run.revision == revision
            && run.assignment.id == id
            && run.execution_id == format!("{PREFIX}{id}"),
        "Invalid Engine checkpoint identity"
    );
    Ok(run)
}

pub async fn owns(server: &dyn AssistantHost, id: &str) -> Result<bool> {
    Ok(jeeves_state::workbench::is_active(server.pool(), id).await?)
}

pub fn kick(server: &dyn AssistantHost, sink: &dyn EventOutlet, id: &str) {
    let (server, sink, id) = (server.clone_host(), sink.clone_box(), id.to_owned());
    tokio::spawn(async move {
        let (server, sink) = (server.as_ref(), sink.as_ref());
        let lock = server.session_write_lock(&format!("document-worker:{id}"));
        let _worker = lock.lock().await;
        if let Err(error) = drive(server, sink, &id).await {
            eprintln!("(jeeves) document {id} stopped: {error}");
            let _ = attention(server, sink, &id, &error.to_string())
                .await
                .inspect_err(|e| eprintln!("(jeeves) document status: {e}"));
        }
    });
}

async fn attention(
    server: &dyn AssistantHost,
    sink: &dyn EventOutlet,
    id: &str,
    reason: &str,
) -> Result<()> {
    let mut tx = server.pool().begin().await?;
    let held = jeeves_state::workbench::hold_attention(&mut tx, id, reason).await?;
    if held {
        jeeves_state::workbench::hold_run(&mut tx, id, reason).await?;
    }
    tx.commit().await?;
    changed(server, sink, id).await
}

async fn changed(server: &dyn AssistantHost, sink: &dyn EventOutlet, id: &str) -> Result<()> {
    if let Some(task) = server.tasks().get(id).await? {
        server
            .publish_task_state(sink, &task, task.last_stop_reason.as_deref())
            .await;
    }
    Ok(())
}

async fn drive(server: &dyn AssistantHost, sink: &dyn EventOutlet, id: &str) -> Result<()> {
    let control = server.session_write_lock(&format!("task-control:{id}"));
    let held = control.lock().await;
    if !owns(server, id).await? {
        return Ok(());
    }
    let task = server
        .tasks()
        .get(id)
        .await?
        .context("missing document task")?;
    if task.status != jeeves_state::TaskStatus::Running {
        return Ok(());
    }
    let mut run = load(server.pool(), id).await?;
    let home = server.home();
    let inbox = LocalInbox::open(&home.join("engine"), false).await?;
    ensure!(
        run.assignment.inbox == inbox.id,
        "Document receiver identity changed"
    );
    let journal = Checkpoints {
        pool: server.pool(),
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
        let durable = server
            .reserve_durable_turn(&turn, &turn)
            .await
            .map_err(anyhow::Error::msg)?;
        let (interrupt, slot) = (durable.interrupt, durable.slot);
        server.home_capacity().await.map_err(anyhow::Error::msg)?;
        let model = React::open(&home, profile)?.wrap_provider(|route| {
            crate::workbench::turn::meter::for_owner(
                server.pool(),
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
        held
    };
    if !server
        .tasks()
        .get(id)
        .await?
        .is_some_and(|t| t.status == jeeves_state::TaskStatus::Running)
    {
        return Ok(());
    }
    graph::drive(
        &jeeves_config::profile::LoadedProfile::personal(&home)?,
        &mut run,
        &journal,
        &inbox,
        clock,
    )
    .await?;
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
