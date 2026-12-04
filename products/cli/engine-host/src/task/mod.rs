//! Long tasks: the goal loop's condition with an identity — and a pause button.
//!
//! A goal used to be a string in process memory. Here it becomes a row (`agent_tasks`): named,
//! addressable, suspendable, surviving restarts. Since 0017 the row also stands on its own:
//! it may belong to no session, it carries acceptance conditions, a budget, and what has been
//! spent. The goal loop is still the engine that drives rounds; this module is the ledger and
//! the human's switches.
//!
//! Discipline:
//! * **A task may exist without a session.** "Do this thing" does not require a conversation.
//! * **Every method here is human-only.** The model has no task tool; "the model assigning
//!   itself long work" is not forbidden — it does not exist.
//! * **Suspending keeps the checkpoint.** A suspension is not a stop: the turn's working
//!   memory stays `suspended` in state.db, and `task/resume` continues from it — finished
//!   tools are not re-run. `task/cancel` is the stop, and it abandons the checkpoint.
//! * **Nothing is silent.** Every transition sends `TaskUpdated` (the hub folds it into a ping)
//!   and the reason is stored, not dropped.

pub use jeeves_runtime::task_files as files;
pub mod git_checkpoint;
pub use jeeves_runtime::task_inputs as inputs;
pub use jeeves_runtime::task_integration as integration;
pub mod notices;
pub use jeeves_coding::worktree;
pub use jeeves_runtime::task_operations as operations;
pub use jeeves_runtime::task_recovery as recovery;
pub use jeeves_runtime::task_review as review;
pub use jeeves_runtime::task_root as workspace;

pub trait HandoffCommit: Send + Sync {
    fn instruction(&self) -> &str;
    fn commit<'a>(
        &'a self,
        conn: &'a mut sqlx::SqliteConnection,
        id: &'a str,
    ) -> crate::extension::BoxFuture<'a, anyhow::Result<()>>;
}
use jeeves_protocol::{
    ErrorObject, ServerNotification, TaskActionParams, TaskCreateParams, TaskEnvelope,
    TaskUpdatedNotification,
};
use jeeves_runtime::events::EventOutlet;
use jeeves_state::{TaskRow, TaskStatus, dispatch::TaskDispatch};

use crate::{Server, rpc_error::internal, rpc_error::invalid};

pub use jeeves_runtime::task_service::{
    artifacts, events, get, list, normalise_acceptance, reload, runs, split_checks, view, view_of,
};

pub async fn publish_state(
    server: &Server,
    sink: &dyn crate::host::EventOutlet,
    row: &TaskRow,
    reason: Option<&str>,
) {
    notify(sink, row, reason);
    if row.status == TaskStatus::Done {
        let queue = jeeves_state::dispatch::TaskDispatch::new(server.engine.pool.clone());
        match queue.has_ready_dependents(&row.id).await {
            Ok(true) => {
                jeeves_runtime::task_workers::kick(Box::new(server.clone()), sink.clone_box())
            }
            Ok(false) => (),
            Err(error) => {
                eprintln!("(jeeves) task {}: dependent lookup failed: {error}", row.id)
            }
        }
    }
}

pub fn notify(sink: &dyn crate::host::EventOutlet, row: &TaskRow, reason: Option<&str>) {
    sink.notification(ServerNotification::TaskUpdated(TaskUpdatedNotification {
        task_id: row.id.clone(),
        session_id: row.session_id.clone(),
        status: row.status.as_str().to_string(),
        rounds_used: row.rounds_used,
        reason: reason.map(str::to_string),
    }));
}

/// Read back the row after a write so the caller answers with the authoritative state.
/// Same for the budget: a zero or negative cap is a typo, not an intention.
pub use crate::error::normalise_budget;

pub async fn create(
    server: &Server,
    params: TaskCreateParams,
) -> Result<TaskEnvelope, ErrorObject> {
    create_with_handoff(server, params, None).await
}

pub async fn create_with_handoff(
    server: &Server,
    params: TaskCreateParams,
    handoff: Option<&dyn HandoffCommit>,
) -> Result<TaskEnvelope, ErrorObject> {
    let title = params.title.trim();
    if title.is_empty() {
        return Err(invalid("a task needs a name"));
    }
    let session = params
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let dependencies = params.depends_on_task_ids.as_deref().unwrap_or_default();
    if dependencies.len() > 8 {
        return Err(invalid("a task can wait for at most eight other tasks"));
    }
    for (index, prerequisite) in dependencies.iter().enumerate() {
        if dependencies[..index].contains(prerequisite) {
            return Err(invalid("task prerequisites must be distinct"));
        }
        let row = server
            .engine
            .tasks
            .get(prerequisite)
            .await
            .map_err(internal)?;
        if !row.is_some_and(|row| row.session_id.as_deref() == session) {
            return Err(invalid(
                "a prerequisite task is unavailable in this conversation",
            ));
        }
    }
    let max_rounds = params
        .max_rounds
        .unwrap_or_else(|| server.settings().goal_max_rounds)
        .max(1);
    let goal = params
        .goal_condition
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let goal_draft = params
        .goal_draft
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    if goal.is_some() && goal_draft.is_some() {
        return Err(invalid(
            "a task takes either a confirmed goal or a drafted one, not both",
        ));
    }
    let tier = crate::route::clean_tier(params.tier.as_deref())?;
    let coding = server.settings().has_capability("coding");
    if !coding
        && (params.repo.is_some()
            || params.parent_task_id.is_some()
            || !params.code_checks.is_empty())
    {
        return Err(invalid(
            "Repository tasks and edit checks require the coding capability",
        ));
    }
    let (edit_checks, final_checks) = split_checks(&params.code_checks)?;
    let mut acceptance = params.acceptance.clone();
    acceptance.extend(final_checks);
    let pack = server.host.extension.prepare_task_pack(
        params.capability_pack.as_deref(),
        handoff
            .filter(|_| params.capability_pack.is_some())
            .map(|h| h.instruction()),
        params.evidence_reads.is_some(),
        &mut acceptance,
    )?;
    if (pack.is_some() || params.evidence_reads.is_some())
        && (!server.settings().has_capability("deep-research")
            || !server.settings().permits_network())
    {
        return Err(invalid("Evidence capabilities disabled by agent profile"));
    }
    let acceptance_json = normalise_acceptance(&acceptance)?;
    let budget_json = normalise_budget(params.budget.as_ref())?;
    let id = workspace::task_id();
    let repo = params
        .repo
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty());
    let parent = params.parent_task_id.as_deref();
    let parent_lock = parent.map(|id| server.session_write_lock(&format!("task-control:{id}")));
    let _parent_guard = match &parent_lock {
        Some(lock) => Some(lock.lock().await),
        None => None,
    };
    let parent_root = if let Some(parent) = parent {
        if repo.is_some() || params.cwd.is_some() {
            return Err(invalid(
                "parentTaskId chooses the repository; omit repo and cwd",
            ));
        }
        Some(integration::parent_root(server, parent).await?)
    } else {
        None
    };
    let cwd = crate::turn::resolve_turn_cwd(&params.cwd)?;
    let implicit_repo = match (repo, parent_root.as_ref(), cwd.as_ref()) {
        (None, None, Some(path)) if coding => worktree::clean_repository(path.clone()).await,
        _ => None,
    };
    let repo = parent_root.as_deref().or(repo).or(implicit_repo.as_deref());
    let cwd_path = match (repo, cwd.filter(|_| implicit_repo.is_none())) {
        (Some(_), Some(_)) => return Err(invalid("give either a repo or a cwd, not both")),
        (Some(repo), None) => {
            Some(worktree::ensure(server.home(), id.clone(), repo.to_string()).await?)
        }
        (None, Some(path)) => Some(path),
        (None, None) => Some(workspace::allocate(server, &id, title).await?),
    };
    let cwd_text = cwd_path.as_ref().map(|path| path.display().to_string());
    let task = jeeves_state::NewTask {
        id: &id,
        session_id: session,
        title,
        goal_condition: goal,
        goal_draft,
        acceptance_json: &acceptance_json,
        budget_json: &budget_json,
        cwd: cwd_text.as_deref(),
        max_rounds,
        tier: tier.as_deref(),
    };
    let evidence_registry = if params.evidence_reads.is_some() || pack.is_some() {
        let settings = server.settings();
        if settings.permits_network() {
            server.host.mcp.refresh(&settings.home).await;
        }
        Some(crate::enabled_tools(
            &crate::connector_settings::apply(
                &settings.home,
                &server.host.mcp.apply(&server.host.tools),
            ),
            &settings,
        ))
    } else {
        None
    };
    let mut tx = server.engine.pool.begin().await.map_err(internal)?;
    jeeves_state::Tasks::insert(&mut tx, task, parent)
        .await
        .map_err(internal)?;
    let pack_home = server.home();
    if let Some(registry) = &evidence_registry {
        server
            .host
            .extension
            .save_task_evidence_scope(
                &mut tx,
                &id,
                handoff.map_or(title, |h| h.instruction()),
                params.evidence_reads.as_ref(),
                &acceptance_json,
                pack.as_deref().map(|id| (pack_home.as_path(), id)),
                registry,
            )
            .await?;
    }
    for prerequisite in dependencies {
        TaskDispatch::add_dependency_on(&mut tx, &id, prerequisite)
            .await
            .map_err(internal)?;
    }
    if let Some(handoff) = handoff {
        handoff.commit(&mut tx, &id).await.map_err(internal)?;
    }
    tx.commit().await.map_err(internal)?;
    if let Some(path) = &cwd_path {
        jeeves_config::workspaces::record_workspace(&server.home(), &path.display().to_string());
    }

    if repo.is_some() {
        let path = cwd_path.as_deref().expect("Git task worktree");
        if let Err(error) = review::remember_base(server, &id, path).await {
            eprintln!("(jeeves) task {id}: could not record the Git review baseline: {error}");
        }
    }

    if !edit_checks.is_empty() {
        let json = serde_json::to_string(&edit_checks).map_err(|e| invalid(e.to_string()))?;
        jeeves_state::EditChecks::new(server.engine.pool.clone())
            .set(&id, &json)
            .await
            .map_err(|e| invalid(format!("the task's edit checks were not saved: {e}")))?;
    }
    let row = reload(server, &id).await?;
    Ok(TaskEnvelope {
        task: view(server, &row).await?,
    })
}

/// Explicit human authorization for one durable initial execution.
pub async fn start(
    server: &Server,
    sink: &dyn EventOutlet,
    params: jeeves_protocol::TaskStartParams,
) -> Result<TaskEnvelope, ErrorObject> {
    start_with_origin(server, sink, params, None).await
}

pub async fn start_with_origin(
    server: &Server,
    sink: &dyn EventOutlet,
    params: jeeves_protocol::TaskStartParams,
    origin_message_id: Option<&str>,
) -> Result<TaskEnvelope, ErrorObject> {
    if server.resolved().is_none() {
        return Err(invalid("Configure a model before starting a task"));
    }
    let lock = server.session_write_lock(&format!("task-control:{}", params.task_id));
    let _guard = lock.lock().await;
    let row = reload(server, &params.task_id).await?;
    integration::require_integrated(server, &row.id).await?;
    jeeves_state::dispatch::TaskDispatch::new(server.engine.pool.clone())
        .enqueue_with_origin(
            &row.id,
            &params.message,
            &serde_json::to_string(&params.attachments.unwrap_or_default())
                .map_err(|e| invalid(e.to_string()))?,
            origin_message_id,
        )
        .await
        .map_err(|e| invalid(format!("Task was not queued: {e}")))?;
    let task = view(server, &row).await;
    let reason = if task
        .as_ref()
        .is_ok_and(|task| task.waiting_for_task_ids.is_some())
    {
        "queued; waiting for verified prerequisite tasks"
    } else {
        "queued for independent execution"
    };
    notify(sink, &row, Some(reason));
    crate::task::dispatch::kick(server.clone(), sink.clone_box());
    Ok(TaskEnvelope { task: task? })
}

/// Pause: the running turn is interrupted, but its checkpoint is **kept** (status `suspended`),
/// so resuming continues instead of replaying. The flag tells `finalize_turn` which of the two
/// exits this is — a human pause, not a stop.
pub async fn suspend(
    server: &Server,
    sink: &dyn EventOutlet,
    params: TaskActionParams,
) -> Result<TaskEnvelope, ErrorObject> {
    let row = reload(server, &params.task_id).await?;
    let control = server.session_write_lock(&format!("task-control:{}", row.id));
    let _control = control.lock().await;
    let row = reload(server, &params.task_id).await?;
    let reason = params
        .reason
        .as_deref()
        .unwrap_or("paused by the user")
        .to_string();
    jeeves_runtime::waits::pause(&server.engine.pool, &row.id, &reason)
        .await
        .map_err(invalid)?;
    server.host.browser.stop_task(&row.id, false).await;
    if let Some(turn_id) = &row.current_turn_id
        && !server.suspend_turn(turn_id)
    {
        eprintln!("(jeeves) task {turn_id} is no longer running; marking it suspended");
    }
    let row = reload(server, &row.id).await?;
    notify(sink, &row, Some(&reason));
    Ok(TaskEnvelope {
        task: view(server, &row).await?,
    })
}

/// Continue: a suspended (or attention-needing) task goes back to running. If its turn left a
/// `suspended` checkpoint, that turn continues from where it stopped; otherwise the task waits
/// for the next human message to drive it.
pub async fn resume(
    server: &Server,
    sink: &dyn EventOutlet,
    params: TaskActionParams,
) -> Result<TaskEnvelope, ErrorObject> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let row = reload(server, &params.task_id).await?;
        if !matches!(
            row.status,
            TaskStatus::Suspended | TaskStatus::NeedsAttention
        ) {
            break;
        }
        let checkpoint = crate::task::recovery::checkpoint(&server.engine.pool, &row).await?;
        let turn_id = checkpoint
            .as_ref()
            .map(|cp| cp.turn_id.as_str())
            .or(row.current_turn_id.as_deref());
        let active = turn_id.is_some_and(|id| {
            server
                .active_turns(None)
                .iter()
                .any(|(active, _, _)| active == id)
        });
        if !active {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(invalid(
                "Previous execution is still stopping; continue again after it stops",
            ));
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    resume_ready(server, sink, params).await
}

async fn resume_ready(
    server: &Server,
    sink: &dyn EventOutlet,
    params: TaskActionParams,
) -> Result<TaskEnvelope, ErrorObject> {
    let row = reload(server, &params.task_id).await?;
    let control = server.session_write_lock(&format!("task-control:{}", row.id));
    let _control = control.lock().await;
    let row = reload(server, &params.task_id).await?;
    if server
        .host
        .extension
        .document_owns(server, &row.id)
        .await
        .map_err(internal)?
    {
        server
            .host
            .extension
            .document_resume(server, sink, &row)
            .await
            .map_err(invalid)?;
        return Ok(TaskEnvelope {
            task: view(server, &reload(server, &row.id).await?).await?,
        });
    }
    if let Some(wait) = jeeves_runtime::waits::resumed_wait(&server.engine.pool, &row)
        .await
        .map_err(invalid)?
    {
        crate::task::waits::arm(server.clone(), sink.clone_box(), wait);
        return Ok(TaskEnvelope {
            task: view(server, &reload(server, &row.id).await?).await?,
        });
    }
    if row.status == TaskStatus::Running {
        return Ok(TaskEnvelope {
            task: view(server, &row).await?,
        });
    }
    if !matches!(
        row.status,
        TaskStatus::Suspended | TaskStatus::NeedsAttention
    ) {
        return Err(invalid(format!(
            "only a suspended task, or one waiting for your call, can resume (currently {})",
            row.status
        )));
    }
    let unstarted = jeeves_state::dispatch::TaskDispatch::new(server.engine.pool.clone())
        .resume_unstarted(&row.id)
        .await
        .map_err(|e| invalid(format!("Cannot resume queued task: {e}")))?;
    if unstarted {
        let row = reload(server, &row.id).await?;
        notify(sink, &row, Some("queued task resumed by the user"));
        crate::task::dispatch::kick(server.clone(), sink.clone_box());
        return Ok(TaskEnvelope {
            task: view(server, &row).await?,
        });
    }
    let mut checkpoint = crate::task::recovery::checkpoint(&server.engine.pool, &row).await?;
    if let Some(checkpoint) = &mut checkpoint {
        jeeves_runtime::waits::resume_checkpoint(&server.engine.pool, &row.id, checkpoint)
            .await
            .map_err(invalid)?;
    } else {
        if jeeves_state::dispatch::TaskDispatch::new(server.engine.pool.clone())
            .get(&row.id)
            .await
            .map_err(|e| invalid(format!("Cannot read task dispatch: {e}")))?
            .is_some()
        {
            return Err(invalid(
                "Task has no safe resumable checkpoint; reconcile the execution before starting another attempt",
            ));
        }
        server
            .engine
            .tasks
            .resume(&row.id)
            .await
            .map_err(|e| invalid(format!("The resume was not recorded: {e}")))?;
    }
    let row = reload(server, &row.id).await?;
    notify(sink, &row, Some("resumed by the user"));
    crate::task::dispatch::kick(server.clone(), sink.clone_box());
    if let Some(checkpoint) = checkpoint {
        crate::resume::schedule_resume(server, sink, checkpoint);
    }
    Ok(TaskEnvelope {
        task: view(server, &row).await?,
    })
}

/// Stop: interrupt whatever is running and close the row as `cancelled`. The checkpoint goes
/// `abandoned` — a cancelled task must never auto-continue on the next boot.
pub async fn cancel(
    server: &Server,
    sink: &dyn EventOutlet,
    params: TaskActionParams,
) -> Result<TaskEnvelope, ErrorObject> {
    let row = reload(server, &params.task_id).await?;
    let control = server.session_write_lock(&format!("task-control:{}", row.id));
    let _control = control.lock().await;
    let row = reload(server, &params.task_id).await?;
    if server
        .host
        .extension
        .document_owns(server, &row.id)
        .await
        .map_err(internal)?
    {
        server
            .host
            .extension
            .document_cancel(server, sink, &row)
            .await
            .map_err(invalid)?;
        return Ok(TaskEnvelope {
            task: view(server, &reload(server, &row.id).await?).await?,
        });
    }
    if row.status.is_terminal() {
        return Ok(TaskEnvelope {
            task: view(server, &row).await?,
        });
    }
    let reason = params.reason.as_deref().unwrap_or("cancelled by the user");
    server
        .engine
        .tasks
        .cancel(&row.id, reason)
        .await
        .map_err(|e| invalid(format!("The cancellation was not recorded: {e}")))?;
    server.host.browser.stop_task(&row.id, true).await;
    if let Some(turn_id) = &row.current_turn_id {
        server.interrupt_turn(turn_id);
    }
    if let (Some(host), Ok(jobs)) = (
        &server.host.jobs,
        jeeves_state::Jobs::new(server.engine.pool.clone())
            .for_task(&row.id)
            .await,
    ) {
        for job in jobs.iter().filter(|job| job.status == "running") {
            if let Err(e) = host.kill(&job.owner, &job.id).await {
                eprintln!("(jeeves) task job {} could not be stopped: {e}", job.id);
            }
        }
    }
    let row = reload(server, &row.id).await?;
    notify(sink, &row, Some(reason));
    Ok(TaskEnvelope {
        task: view(server, &row).await?,
    })
}

pub mod contract;
pub mod dispatch;

pub mod waits;

#[cfg(test)]
#[cfg(test)]
#[cfg(test)]
mod operations_tests;

#[cfg(test)]
mod dispatch_tests;
#[cfg(test)]
mod recovery_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod waits_tests;

/// Take the person's answer on the drafted "done when" line. Accepting it turns the draft into
/// the task's goal condition, so later rounds are judged against it; declining drops the draft.
///
/// This is the only path that can activate a drafted goal, and only a human control reaches it:
/// the model can write a draft but can never answer for the person.
pub async fn confirm_goal(
    server: &Server,
    sink: &dyn EventOutlet,
    params: jeeves_protocol::TaskGoalConfirmParams,
) -> Result<TaskEnvelope, ErrorObject> {
    let control = server.session_write_lock(&format!("task-control:{}", params.task_id));
    let _guard = control.lock().await;
    let row = reload(server, &params.task_id).await?;
    if row.goal_draft.is_none() {
        return Err(invalid("this task has no drafted goal to answer"));
    }
    let answered = if params.accept
        && server
            .host
            .extension
            .document_owns(server, &row.id)
            .await
            .map_err(internal)?
    {
        server
            .host
            .extension
            .document_activate_goal(server, &row)
            .await
            .map_err(|e| invalid(e.to_string()))?
    } else {
        server
            .engine
            .tasks
            .confirm_goal_draft(&row.id, params.accept)
            .await
            .map_err(|e| invalid(format!("the answer was not recorded: {e}")))?
    };
    if !answered {
        return Err(invalid(
            "the drafted goal was already answered; reload the task",
        ));
    }
    let row = reload(server, &row.id).await?;
    let reason = if params.accept {
        "goal confirmed by the user"
    } else {
        "drafted goal declined by the user"
    };
    if let Err(e) = server
        .engine
        .events
        .append(&row.id, None, "goal_draft_answered", Some(reason))
        .await
    {
        eprintln!("(jeeves) the goal answer was not recorded on the timeline: {e}");
    }
    notify(sink, &row, Some(reason));
    Ok(TaskEnvelope {
        task: view(server, &row).await?,
    })
}
