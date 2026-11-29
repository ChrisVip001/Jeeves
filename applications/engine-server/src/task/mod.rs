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

#[cfg(feature = "assistant")]
pub(crate) mod document;
#[cfg(not(feature = "assistant"))]
use crate::headless::document;
pub(crate) use jeeves_runtime::task_files as files;
pub(crate) mod git_checkpoint;
pub(crate) use jeeves_runtime::task_inputs as inputs;
pub(crate) use jeeves_runtime::task_integration as integration;
pub(crate) use jeeves_runtime::task_notices as notices;
pub(crate) use jeeves_runtime::task_operations as operations;
pub(crate) use jeeves_runtime::task_recovery as recovery;
pub(crate) use jeeves_runtime::task_review as review;
pub(crate) use jeeves_runtime::task_root as workspace;
pub(crate) use jeeves_runtime::task_worktree as worktree;

#[cfg(not(feature = "assistant"))]
use crate::headless::handoff as interaction_handoff;
#[cfg(feature = "assistant")]
use crate::interaction::handoff as interaction_handoff;
use jeeves_protocol::{
    AcceptanceView, AgentTaskView, ArtifactView, BudgetView, ErrorObject, RunView,
    ServerNotification, SpentView, TaskActionParams, TaskArtifactsResponse, TaskCreateParams,
    TaskEnvelope, TaskListResponse, TaskRunsResponse, TaskUpdatedNotification, TaskViewResponse,
};
use jeeves_state::{TaskRow, TaskStatus, dispatch::TaskDispatch};

use crate::{EventSink, Server, narrow, rpc_error::internal, rpc_error::invalid};
use jeeves_verification::verify::Acceptance;

fn stored<T: serde::de::DeserializeOwned>(field: &str, json: &str) -> Result<T, ErrorObject> {
    serde_json::from_str(json)
        .map_err(|e| internal(format!("Cannot read stored task {field}: {e}")))
}

/// The protocol view of a row — one modelling, shared by every method.
///
/// `async` because the run count is a second read: the card says "executed N times", and that
/// number has to come from the run ledger, not from a guess.
pub(crate) async fn view(server: &Server, row: &TaskRow) -> Result<AgentTaskView, ErrorObject> {
    let run_count = server
        .engine
        .runs
        .count_by_task(&row.id)
        .await
        .map(narrow)
        .map_err(internal)?;
    let wt = worktree::of(&server.settings().home, &row.id, row.cwd.as_deref());
    let source = match jeeves_state::task_sources::get(&server.engine.pool, &row.id).await {
        Ok(source) => source.map(|s| jeeves_protocol::InteractionSource {
            channel: s.channel,
            account_id: s.account_id,
            chat_id: s.chat_id,
            message_id: s.message_id,
            sender_id: s.sender_id,
        }),
        Err(error) => {
            eprintln!("(jeeves) task source unavailable: {error}");
            None
        }
    };
    let queue = TaskDispatch::new(server.engine.pool.clone());
    let dispatch = match queue.get(&row.id).await {
        Ok(dispatch) => dispatch,
        Err(error) => {
            eprintln!("(jeeves) task dispatch view unavailable: {error}");
            None
        }
    };
    let input_condition =
        match jeeves_state::external_waits::ExternalWaits::new(server.engine.pool.clone())
            .get(&row.id)
            .await
        {
            Ok(condition) => condition.map(crate::task::inputs::view),
            Err(error) => {
                eprintln!("(jeeves) task input view unavailable: {error}");
                None
            }
        };
    let budget: BudgetView = stored("budget", &row.budget_json)?;
    let waiting_for = if row.status.is_open() && row.current_turn_id.is_none() {
        queue
            .unresolved_dependencies(&row.id)
            .await
            .map_err(internal)?
    } else {
        Vec::new()
    };
    Ok(AgentTaskView {
        waiting_for_task_ids: (!waiting_for.is_empty()).then_some(waiting_for),
        parent_task_id: row.parent_task_id.clone(),
        input_condition,
        execution_session_id: dispatch.as_ref().map(|d| d.session_id.clone()),
        dispatch_state: dispatch.map(|d| d.state),
        id: row.id.clone(),
        session_id: row.session_id.clone(),
        title: row.title.clone(),
        goal_condition: row.goal_condition.clone(),
        goal_draft: row.goal_draft.clone(),
        status: row.status.as_str().to_string(),
        rounds_used: row.rounds_used,
        max_rounds: row.max_rounds,
        tier: row.tier.clone(),
        current_turn_id: row.current_turn_id.clone(),
        suspend_reason: row.suspend_reason.clone(),
        last_stop_reason: row.last_stop_reason.clone(),
        acceptance: stored("acceptance", &row.acceptance_json)?,
        checks: stored("checks", &row.checks_json)?,
        budget: (budget.wall_ms.is_some() || budget.tokens.is_some() || budget.tools.is_some())
            .then_some(budget),
        spent: SpentView {
            wall_ms: narrow(row.spent_wall_ms),
            tokens: narrow(row.spent_tokens),
            tools: narrow(row.spent_tools),
        },
        cwd: row.cwd.clone(),
        worktree_path: wt.as_ref().map(|w| w.0.clone()),
        branch: wt.map(|w| w.1),
        run_count,
        source,
        created_at: row.created_at.clone(),
        finished_at: row.finished_at.clone(),
    })
}

pub(crate) async fn publish_state(
    server: &Server,
    sink: &EventSink,
    row: &TaskRow,
    reason: Option<&str>,
) {
    notify(sink, row, reason);
    if row.status == TaskStatus::Done {
        let queue = jeeves_state::dispatch::TaskDispatch::new(server.engine.pool.clone());
        match queue.has_ready_dependents(&row.id).await {
            Ok(true) => crate::task::dispatch::kick(server.clone(), sink.clone()),
            Ok(false) => (),
            Err(error) => {
                eprintln!("(jeeves) task {}: dependent lookup failed: {error}", row.id)
            }
        }
    }
}

pub(crate) fn notify(sink: &EventSink, row: &TaskRow, reason: Option<&str>) {
    sink.notification(ServerNotification::TaskUpdated(TaskUpdatedNotification {
        task_id: row.id.clone(),
        session_id: row.session_id.clone(),
        status: row.status.as_str().to_string(),
        rounds_used: row.rounds_used,
        reason: reason.map(str::to_string),
    }));
}

/// Read back the row after a write so the caller answers with the authoritative state.
async fn reload(server: &Server, id: &str) -> Result<TaskRow, ErrorObject> {
    server
        .engine
        .tasks
        .get(id)
        .await
        .map_err(|e| internal(format!("the task could not be read back: {e}")))?
        .ok_or_else(|| invalid("no such task"))
}

/// Normalise + validate the acceptance list. Refusing at creation is deliberate: a condition
/// nobody can check would sit on the card looking authoritative while never failing.
pub(crate) fn normalise_acceptance(views: &[AcceptanceView]) -> Result<String, ErrorObject> {
    let mut normalised = Vec::with_capacity(views.len());
    for (index, view) in views.iter().enumerate() {
        let acceptance = Acceptance::from_view(view)
            .map_err(|why| invalid(format!("acceptance check {} is invalid: {why}", index + 1)))?;
        let mut view = view.clone();
        if view
            .label
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .is_none()
        {
            view.label = Some(acceptance.label());
        }
        if view.min.is_none() {
            view.min = Some(1);
        }
        normalised.push(view);
    }
    serde_json::to_string(&normalised).map_err(|e| {
        invalid(format!(
            "the acceptance criteria could not be written as JSON: {e}"
        ))
    })
}

#[cfg(not(feature = "assistant"))]
pub(crate) use crate::headless::normalise_budget;
/// Same for the budget: a zero or negative cap is a typo, not an intention.
#[cfg(feature = "assistant")]
pub(crate) use jeeves_assistant::error::normalise_budget;

pub(crate) async fn create(
    server: &Server,
    params: TaskCreateParams,
) -> Result<TaskEnvelope, ErrorObject> {
    create_with_handoff(server, params, None).await
}

pub(crate) async fn create_with_handoff(
    server: &Server,
    params: TaskCreateParams,
    handoff: Option<&interaction_handoff::Assignment<'_>>,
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
    let pack = jeeves_research_pack::capability_pack::select(
        params.capability_pack.as_deref(),
        handoff
            .filter(|_| params.capability_pack.is_some())
            .map(|h| h.instruction),
        params.evidence_reads.is_some(),
    )
    .map_err(|e| invalid(e.to_string()))?;
    let tier = crate::route::clean_tier(params.tier.as_deref())?;
    let (edit_checks, final_checks) = split_checks(&params.code_checks)?;
    let mut acceptance = params.acceptance.clone();
    acceptance.extend(final_checks);
    jeeves_research_pack::capability_pack::require_checks(pack, &mut acceptance);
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
        (None, None, Some(path)) => worktree::clean_repository(path.clone()).await,
        _ => None,
    };
    let repo = parent_root.as_deref().or(repo).or(implicit_repo.as_deref());
    let cwd_path = match (repo, cwd.filter(|_| implicit_repo.is_none())) {
        (Some(_), Some(_)) => return Err(invalid("give either a repo or a cwd, not both")),
        (Some(repo), None) => {
            Some(worktree::ensure(server.settings().home, id.clone(), repo.to_string()).await?)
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
        server.host.mcp.refresh(&settings.home).await;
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
    let pack_home = server.settings().home;
    if let Some(registry) = &evidence_registry {
        jeeves_research_pack::evidence_scope::save(
            &mut tx,
            &id,
            handoff.map_or(title, |h| h.instruction),
            params.evidence_reads.as_ref(),
            &acceptance_json,
            pack.map(|id| (pack_home.as_path(), id)),
            registry,
        )
        .await
        .map_err(|e| invalid(e.to_string()))?;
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
        jeeves_config::workspaces::record_workspace(
            &server.settings().home,
            &path.display().to_string(),
        );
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

/// `after: final` checks become `commandSucceeds` conditions; `after: edit` ones are returned to
/// be stored. Anything else is refused, with the check's name.
fn split_checks(
    checks: &[jeeves_protocol::CodeCheckSpec],
) -> Result<(Vec<jeeves_protocol::CodeCheckSpec>, Vec<AcceptanceView>), ErrorObject> {
    let (mut edit, mut last) = (Vec::new(), Vec::new());
    for check in checks {
        if check.argv.is_empty() || check.argv[0].trim().is_empty() {
            return Err(invalid(format!("check '{}' has no command", check.name)));
        }
        match check.after.as_str() {
            "edit" => edit.push(check.clone()),
            "final" => last.push(AcceptanceView {
                kind: "commandSucceeds".into(),
                label: Some(format!(
                    "check '{}': `{}` exits 0",
                    check.name,
                    check.argv.join(" ")
                )),
                argv: Some(check.argv.clone()),
                ..Default::default()
            }),
            other => {
                return Err(invalid(format!(
                    "check '{}': after must be 'edit' or 'final', not '{other}'",
                    check.name
                )));
            }
        }
    }
    Ok((edit, last))
}

/// Explicit human authorization for one durable initial execution.
pub(crate) async fn start(
    server: &Server,
    sink: &EventSink,
    params: jeeves_protocol::TaskStartParams,
) -> Result<TaskEnvelope, ErrorObject> {
    start_with_origin(server, sink, params, None).await
}

pub(crate) async fn start_with_origin(
    server: &Server,
    sink: &EventSink,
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
    crate::task::dispatch::kick(server.clone(), sink.clone());
    Ok(TaskEnvelope { task: task? })
}

pub(crate) async fn list(
    server: &Server,
    cursor: Option<&str>,
) -> Result<TaskListResponse, ErrorObject> {
    let mut rows = server
        .engine
        .tasks
        .page(cursor, 101)
        .await
        .map_err(internal)?;
    let next_cursor = if rows.len() > 100 {
        rows.pop();
        rows.last().map(|r| r.id.clone())
    } else {
        None
    };
    let mut tasks = Vec::with_capacity(rows.len());
    for row in &rows {
        tasks.push(view(server, row).await?);
    }
    Ok(TaskListResponse { tasks, next_cursor })
}

pub(crate) async fn view_of(
    server: &Server,
    session_id: &str,
) -> Result<TaskViewResponse, ErrorObject> {
    let task = match server
        .engine
        .tasks
        .latest(session_id)
        .await
        .map_err(internal)?
    {
        Some(row) => Some(view(server, &row).await?),
        None => None,
    };
    Ok(TaskViewResponse { task })
}

/// `task/get`: address one task by id. The only way in for a task with no session.
pub(crate) async fn get(server: &Server, task_id: &str) -> Result<TaskEnvelope, ErrorObject> {
    let row = reload(server, task_id).await?;
    Ok(TaskEnvelope {
        task: view(server, &row).await?,
    })
}

/// `task/events`: the timeline after a cursor, oldest first, one page at a time.
pub(crate) async fn events(
    server: &Server,
    p: jeeves_protocol::TaskEventsParams,
) -> Result<jeeves_protocol::TaskEventsResponse, ErrorObject> {
    let cursor = p.cursor.unwrap_or(0).max(0);
    let limit = p
        .limit
        .unwrap_or(100)
        .clamp(1, jeeves_state::events::MAX_SINCE);
    let task = p.task_id.as_deref();
    let read = |e: anyhow::Error| invalid(format!("task events could not be read: {e}"));
    let (rows, next) = server
        .engine
        .events
        .since(i64::from(cursor), task, limit)
        .await
        .map_err(read)?;
    let latest = server
        .engine
        .events
        .latest_cursor(task)
        .await
        .map_err(read)?;
    let has_more = latest > next;
    Ok(jeeves_protocol::TaskEventsResponse {
        events: rows
            .into_iter()
            .map(|r| jeeves_protocol::TaskEventView {
                cursor: narrow(r.id),
                task_id: r.task_id,
                run_id: r.run_id,
                seq: r.seq,
                kind: r.kind,
                detail: r.detail,
                at: r.at,
            })
            .collect(),
        next_cursor: narrow(next),
        has_more,
        latest_cursor: narrow(latest),
    })
}

fn delivery_view(row: jeeves_state::completions::DeliveryRow) -> jeeves_protocol::TaskDeliveryView {
    jeeves_protocol::TaskDeliveryView {
        status: row.status,
        summary: row.summary,
        approval_decisions: crate::completion_delivery::approval_decisions(row.approval_decisions),
        run_id: row.run_id,
        at: row.at,
    }
}

/// `task/runs`: every attempt of one task, newest first.
pub(crate) async fn runs(server: &Server, task_id: &str) -> Result<TaskRunsResponse, ErrorObject> {
    let rows = server
        .engine
        .runs
        .list_by_task(task_id, 50)
        .await
        .map_err(internal)?;
    let deliveries = jeeves_state::completions::Completions::new(server.engine.pool.clone())
        .deliveries(task_id, 50)
        .await
        .map_err(internal)?;
    let mut by_run: std::collections::HashMap<String, jeeves_protocol::TaskDeliveryView> =
        std::collections::HashMap::new();
    for row in deliveries {
        if let Some(run_id) = row.run_id.clone() {
            by_run.entry(run_id).or_insert_with(|| delivery_view(row));
        }
    }
    Ok(TaskRunsResponse {
        runs: rows
            .into_iter()
            .map(|row| {
                let delivery = by_run.remove(&row.id);
                Ok(RunView {
                    id: row.id,
                    status: serde_json::from_value(row.status.into()).map_err(|error| {
                        internal(format!("Cannot read stored run status: {error}"))
                    })?,
                    strategy: Some(match row.executor {
                        jeeves_engine::lifecycle::TaskExecutor::React => {
                            jeeves_protocol::StrategyKindView::React
                        }
                        jeeves_engine::lifecycle::TaskExecutor::ReviewedDocument
                        | jeeves_engine::lifecycle::TaskExecutor::Workflow => {
                            jeeves_protocol::StrategyKindView::Workflow
                        }
                        jeeves_engine::lifecycle::TaskExecutor::Hybrid => {
                            jeeves_protocol::StrategyKindView::Hybrid
                        }
                    }),
                    rounds: row.rounds,
                    tokens_in: narrow(row.tokens_in),
                    tokens_out: narrow(row.tokens_out),
                    tools_ok: narrow(row.tools_ok),
                    tools_failed: narrow(row.tools_failed),
                    stop_reason: row.stop_reason,
                    started_at: row.started_at,
                    ended_at: row.ended_at,
                    delivery,
                })
            })
            .collect::<Result<_, ErrorObject>>()?,
    })
}

/// `task/artifacts`: the files this task (or one specific run) produced.
pub(crate) async fn artifacts(
    server: &Server,
    task_id: &str,
    run_id: Option<&str>,
) -> Result<TaskArtifactsResponse, ErrorObject> {
    let completions = jeeves_state::completions::Completions::new(server.engine.pool.clone());
    let (rows, delivery, include_workspace) = match run_id {
        Some(run) => {
            let rows = server
                .engine
                .artifacts
                .list_for_run(task_id, run, 50)
                .await
                .map_err(internal)?;
            let delivery = completions
                .delivery_for_run(task_id, run)
                .await
                .map_err(internal)?;
            let is_latest = server
                .engine
                .runs
                .list_by_task(task_id, 1)
                .await
                .map_err(internal)?
                .first()
                .is_some_and(|latest| latest.id == run);
            (rows, delivery, is_latest)
        }
        None => {
            let rows = server
                .engine
                .artifacts
                .list(task_id, 50)
                .await
                .map_err(internal)?;
            let delivery = completions
                .latest_delivery(task_id)
                .await
                .map_err(internal)?;
            (rows, delivery, true)
        }
    };
    let review_run = run_id.or_else(|| delivery.as_ref().and_then(|row| row.run_id.as_deref()));
    let review = match review_run {
        Some(run) => review::load(server, task_id, run).await.map_err(internal)?,
        None => None,
    };
    let artifacts = rows
        .into_iter()
        .map(|row| ArtifactView {
            run_id: row.run_id,
            written_text: row.written_text,
            workspace_file: None,
            path: row.path,
            bytes: narrow(row.bytes),
            at: row.at,
        })
        .collect();
    let artifacts = if include_workspace
        && let Some(task) = server.engine.tasks.get(task_id).await.map_err(internal)?
    {
        files::list(server.settings().home, task, artifacts).await?
    } else {
        artifacts
    };
    Ok(TaskArtifactsResponse {
        review,
        latest_delivery: delivery.map(delivery_view),
        artifacts,
    })
}

/// Pause: the running turn is interrupted, but its checkpoint is **kept** (status `suspended`),
/// so resuming continues instead of replaying. The flag tells `finalize_turn` which of the two
/// exits this is — a human pause, not a stop.
pub(crate) async fn suspend(
    server: &Server,
    sink: &EventSink,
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
pub(crate) async fn resume(
    server: &Server,
    sink: &EventSink,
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
    sink: &EventSink,
    params: TaskActionParams,
) -> Result<TaskEnvelope, ErrorObject> {
    let row = reload(server, &params.task_id).await?;
    let control = server.session_write_lock(&format!("task-control:{}", row.id));
    let _control = control.lock().await;
    let row = reload(server, &params.task_id).await?;
    if document::owns(server, &row.id).await.map_err(internal)? {
        document::resume(server, sink, &row)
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
        crate::task::waits::arm(server.clone(), sink.clone(), wait);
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
        crate::task::dispatch::kick(server.clone(), sink.clone());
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
    crate::task::dispatch::kick(server.clone(), sink.clone());
    if let Some(checkpoint) = checkpoint {
        crate::resume::schedule_resume(server, sink, checkpoint);
    }
    Ok(TaskEnvelope {
        task: view(server, &row).await?,
    })
}

/// Stop: interrupt whatever is running and close the row as `cancelled`. The checkpoint goes
/// `abandoned` — a cancelled task must never auto-continue on the next boot.
pub(crate) async fn cancel(
    server: &Server,
    sink: &EventSink,
    params: TaskActionParams,
) -> Result<TaskEnvelope, ErrorObject> {
    let row = reload(server, &params.task_id).await?;
    let control = server.session_write_lock(&format!("task-control:{}", row.id));
    let _control = control.lock().await;
    let row = reload(server, &params.task_id).await?;
    if document::owns(server, &row.id).await.map_err(internal)? {
        document::cancel(server, sink, &row)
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

pub(crate) mod contract;
pub(crate) mod dispatch;

pub(crate) mod handoff;
pub(crate) mod waits;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod dispatch_tests;

#[cfg(test)]
mod operations_tests;

#[cfg(test)]
mod waits_tests;

#[cfg(test)]
mod recovery_tests;

/// Take the person's answer on the drafted "done when" line. Accepting it turns the draft into
/// the task's goal condition, so later rounds are judged against it; declining drops the draft.
///
/// This is the only path that can activate a drafted goal, and only a human control reaches it:
/// the model can write a draft but can never answer for the person.
pub(crate) async fn confirm_goal(
    server: &Server,
    sink: &EventSink,
    params: jeeves_protocol::TaskGoalConfirmParams,
) -> Result<TaskEnvelope, ErrorObject> {
    let control = server.session_write_lock(&format!("task-control:{}", params.task_id));
    let _guard = control.lock().await;
    let row = reload(server, &params.task_id).await?;
    if row.goal_draft.is_none() {
        return Err(invalid("this task has no drafted goal to answer"));
    }
    let answered = if params.accept && document::owns(server, &row.id).await.map_err(internal)? {
        document::activate_goal(server, &row)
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
