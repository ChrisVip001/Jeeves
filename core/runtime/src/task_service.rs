//! Generic task views and history queries shared by the workbench host.
use crate::task_host::{TaskServiceHost, internal, invalid, narrow};
use jeeves_protocol::{
    AcceptanceView, AgentTaskView, ArtifactView, BudgetView, ErrorObject, RunView, SpentView,
    TaskArtifactsResponse, TaskEnvelope, TaskEventsResponse, TaskListResponse, TaskRunsResponse,
    TaskViewResponse,
};
use jeeves_state::{TaskRow, completions::DeliveryRow};
use jeeves_verify::verify::Acceptance;

fn stored<T: serde::de::DeserializeOwned>(field: &str, json: &str) -> Result<T, ErrorObject> {
    serde_json::from_str(json)
        .map_err(|error| internal(format!("Cannot read stored task {field}: {error}")))
}

pub async fn view<H: TaskServiceHost>(
    host: &H,
    row: &TaskRow,
) -> Result<AgentTaskView, ErrorObject> {
    let run_count = host
        .runs()
        .count_by_task(&row.id)
        .await
        .map(narrow)
        .map_err(internal)?;
    let worktree = crate::task_worktree::of(&host.home(), &row.id, row.cwd.as_deref());
    let source = host.task_source(&row.id).await;
    let dispatch = host.task_dispatch(&row.id).await;
    let input_condition = host.task_external_wait_view(&row.id).await;
    let budget: BudgetView = stored("budget", &row.budget_json)?;
    let waiting_for = if row.status.is_open() && row.current_turn_id.is_none() {
        host.task_unresolved_dependencies(&row.id)
            .await
            .map_err(internal)?
    } else {
        Vec::new()
    };
    Ok(AgentTaskView {
        waiting_for_task_ids: (!waiting_for.is_empty()).then_some(waiting_for),
        parent_task_id: row.parent_task_id.clone(),
        input_condition,
        execution_session_id: dispatch.as_ref().map(|row| row.session_id.clone()),
        dispatch_state: dispatch.map(|row| row.state),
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
        worktree_path: worktree.as_ref().map(|row| row.0.clone()),
        branch: worktree.map(|row| row.1),
        run_count,
        source,
        created_at: row.created_at.clone(),
        finished_at: row.finished_at.clone(),
    })
}

pub fn normalise_acceptance(views: &[AcceptanceView]) -> Result<String, ErrorObject> {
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
    serde_json::to_string(&normalised).map_err(|error| {
        invalid(format!(
            "the acceptance criteria could not be written as JSON: {error}"
        ))
    })
}

pub fn split_checks(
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

pub async fn reload<H: TaskServiceHost>(host: &H, id: &str) -> Result<TaskRow, ErrorObject> {
    host.tasks()
        .get(id)
        .await
        .map_err(|error| internal(format!("the task could not be read back: {error}")))?
        .ok_or_else(|| invalid("no such task"))
}

pub async fn list<H: TaskServiceHost>(
    host: &H,
    cursor: Option<&str>,
) -> Result<TaskListResponse, ErrorObject> {
    let mut rows = host.tasks().page(cursor, 101).await.map_err(internal)?;
    let next_cursor = if rows.len() > 100 {
        rows.pop();
        rows.last().map(|row| row.id.clone())
    } else {
        None
    };
    let mut tasks = Vec::with_capacity(rows.len());
    for row in &rows {
        tasks.push(view(host, row).await?);
    }
    Ok(TaskListResponse { tasks, next_cursor })
}

pub async fn view_of<H: TaskServiceHost>(
    host: &H,
    session_id: &str,
) -> Result<TaskViewResponse, ErrorObject> {
    let task = match host.tasks().latest(session_id).await.map_err(internal)? {
        Some(row) => Some(view(host, &row).await?),
        None => None,
    };
    Ok(TaskViewResponse { task })
}

pub async fn get<H: TaskServiceHost>(host: &H, task_id: &str) -> Result<TaskEnvelope, ErrorObject> {
    let row = reload(host, task_id).await?;
    Ok(TaskEnvelope {
        task: view(host, &row).await?,
    })
}

pub async fn events<H: TaskServiceHost>(
    host: &H,
    params: jeeves_protocol::TaskEventsParams,
) -> Result<TaskEventsResponse, ErrorObject> {
    let cursor = params.cursor.unwrap_or(0).max(0);
    let limit = params
        .limit
        .unwrap_or(100)
        .clamp(1, jeeves_state::events::MAX_SINCE);
    let task = params.task_id.as_deref();
    let read = |error: anyhow::Error| invalid(format!("task events could not be read: {error}"));
    let (rows, next) = host
        .events()
        .since(i64::from(cursor), task, limit)
        .await
        .map_err(read)?;
    let latest = host.events().latest_cursor(task).await.map_err(read)?;
    let has_more = latest > next;
    Ok(TaskEventsResponse {
        events: rows
            .into_iter()
            .map(|row| jeeves_protocol::TaskEventView {
                cursor: narrow(row.id),
                task_id: row.task_id,
                run_id: row.run_id,
                seq: row.seq,
                kind: row.kind,
                detail: row.detail,
                at: row.at,
            })
            .collect(),
        next_cursor: narrow(next),
        has_more,
        latest_cursor: narrow(latest),
    })
}

fn delivery_view(
    row: DeliveryRow,
    host: &impl TaskServiceHost,
) -> jeeves_protocol::TaskDeliveryView {
    jeeves_protocol::TaskDeliveryView {
        status: row.status,
        summary: row.summary,
        approval_decisions: host.completion_approval_decisions(row.approval_decisions),
        run_id: row.run_id,
        at: row.at,
    }
}

pub async fn runs<H: TaskServiceHost>(
    host: &H,
    task_id: &str,
) -> Result<TaskRunsResponse, ErrorObject> {
    let rows = host
        .runs()
        .list_by_task(task_id, 50)
        .await
        .map_err(internal)?;
    let deliveries = host
        .completions()
        .deliveries(task_id, 50)
        .await
        .map_err(internal)?;
    let mut by_run: std::collections::HashMap<String, jeeves_protocol::TaskDeliveryView> =
        std::collections::HashMap::new();
    for row in deliveries {
        if let Some(run_id) = row.run_id.clone() {
            by_run
                .entry(run_id)
                .or_insert_with(|| delivery_view(row, host));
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
                        jeeves_kernel::lifecycle::TaskExecutor::React => {
                            jeeves_protocol::StrategyKindView::React
                        }
                        jeeves_kernel::lifecycle::TaskExecutor::ReviewedDocument
                        | jeeves_kernel::lifecycle::TaskExecutor::Workflow => {
                            jeeves_protocol::StrategyKindView::Workflow
                        }
                        jeeves_kernel::lifecycle::TaskExecutor::Hybrid => {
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

pub async fn artifacts<H: TaskServiceHost>(
    host: &H,
    task_id: &str,
    run_id: Option<&str>,
) -> Result<TaskArtifactsResponse, ErrorObject> {
    let completions = host.completions();
    let (rows, delivery, include_workspace) = match run_id {
        Some(run) => {
            let rows = host
                .artifacts()
                .list_for_run(task_id, run, 50)
                .await
                .map_err(internal)?;
            let delivery = completions
                .delivery_for_run(task_id, run)
                .await
                .map_err(internal)?;
            let is_latest = host
                .runs()
                .list_by_task(task_id, 1)
                .await
                .map_err(internal)?
                .first()
                .is_some_and(|latest| latest.id == run);
            (rows, delivery, is_latest)
        }
        None => {
            let rows = host.artifacts().list(task_id, 50).await.map_err(internal)?;
            let delivery = completions
                .latest_delivery(task_id)
                .await
                .map_err(internal)?;
            (rows, delivery, true)
        }
    };
    let review_run = run_id.or_else(|| delivery.as_ref().and_then(|row| row.run_id.as_deref()));
    let review = match review_run {
        Some(run) => crate::task_review::load(host, task_id, run)
            .await
            .map_err(internal)?,
        None => None,
    };
    let artifacts: Vec<ArtifactView> = rows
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
        && let Some(task) = host.tasks().get(task_id).await.map_err(internal)?
    {
        crate::task_files::list(host.home(), task, artifacts).await?
    } else {
        artifacts
    };
    Ok(TaskArtifactsResponse {
        review,
        latest_delivery: delivery.map(|row| delivery_view(row, host)),
        artifacts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use jeeves_protocol::{AcceptanceView, CodeCheckSpec};

    #[test]
    fn normalising_an_acceptance_fills_only_derived_fields() {
        let view = AcceptanceView {
            kind: "fileExists".into(),
            path: Some("report.md".into()),
            ..Default::default()
        };
        let stored = normalise_acceptance(&[view]).expect("valid acceptance");
        let back: Vec<AcceptanceView> = serde_json::from_str(&stored).expect("stored JSON");
        assert_eq!(back[0].label.as_deref(), Some("report.md exists"));
        assert_eq!(back[0].min, Some(1));
        assert_eq!(back[0].path.as_deref(), Some("report.md"));
    }

    #[test]
    fn normalising_keeps_a_human_label_and_rejects_a_bad_check() {
        let view = AcceptanceView {
            kind: "fileExists".into(),
            path: Some("report.md".into()),
            label: Some("the human's own wording".into()),
            min: Some(3),
            ..Default::default()
        };
        let stored = normalise_acceptance(&[view]).expect("valid acceptance");
        let back: Vec<AcceptanceView> = serde_json::from_str(&stored).expect("stored JSON");
        assert_eq!(back[0].label.as_deref(), Some("the human's own wording"));
        assert_eq!(back[0].min, Some(3));

        let bad = AcceptanceView {
            kind: "notACheck".into(),
            ..Default::default()
        };
        assert!(normalise_acceptance(&[bad]).is_err());
    }

    #[test]
    fn split_checks_routes_edit_and_final_without_mixing_them() {
        let spec = |name: &str, after: &str| CodeCheckSpec {
            name: name.into(),
            argv: vec!["true".into()],
            after: after.into(),
        };
        let (edit, last) =
            split_checks(&[spec("lint", "edit"), spec("verify", "final")]).expect("valid checks");
        assert_eq!(edit.len(), 1);
        assert_eq!(edit[0].name, "lint");
        assert_eq!(last.len(), 1);
        assert_eq!(last[0].kind, "commandSucceeds");
        assert!(last[0].label.as_deref().unwrap().contains("verify"));
    }

    #[test]
    fn split_checks_refuses_an_unknown_phase_or_empty_command() {
        let mut bad = CodeCheckSpec {
            name: "lint".into(),
            argv: vec!["true".into()],
            after: "later".into(),
        };
        assert!(split_checks(&[bad.clone()]).is_err());
        bad.after = "edit".into();
        bad.argv = vec![" ".into()];
        assert!(split_checks(&[bad]).is_err());
    }
}
