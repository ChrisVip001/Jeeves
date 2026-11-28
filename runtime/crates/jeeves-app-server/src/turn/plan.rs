//! Persisted execution-plan loading and bounded revision.

use crate::Server;
use jeeves_agent::plan::Plan;
use jeeves_provider::Resolved;
use jeeves_state::{Steps, TaskRow};

pub(super) async fn load_plan(
    server: &Server,
    resolved: &Resolved,
    task: Option<&TaskRow>,
    acceptance: &[jeeves_verification::verify::Acceptance],
) -> Option<jeeves_agent::plan::Plan> {
    let mut plan = None;
    if let Some(row) = task {
        match restore(&server.steps, &row.id).await {
            Ok(saved) => {
                plan = saved;
                if plan.is_none() && server.settings().plan_enabled {
                    let labels: Vec<String> = acceptance.iter().map(|item| item.label()).collect();
                    match jeeves_agent::plan::make(
                        resolved,
                        &row.title,
                        row.goal_condition.as_deref(),
                        &labels,
                        None,
                        1,
                    )
                    .await
                    {
                        Ok(made) => match record(&server.steps, &row.id, &made).await {
                            Ok(()) => plan = Some(made),
                            Err(why) => eprintln!(
                                "(jeeves) plan not committed; continuing without it: {why}"
                            ),
                        },
                        Err(why) => {
                            eprintln!("(jeeves) no plan this round (the turn runs anyway): {why}")
                        }
                    }
                }
            }
            Err(why) => {
                eprintln!("(jeeves) saved plan unavailable; no replacement generated: {why}")
            }
        }
    }

    plan
}

pub(super) async fn revise_plan(
    server: &Server,
    resolved: &Resolved,
    task: Option<&TaskRow>,
    acceptance: &[jeeves_verification::verify::Acceptance],
    mut plan: Option<jeeves_agent::plan::Plan>,
    reason: &str,
) -> Option<jeeves_agent::plan::Plan> {
    let task_id = task.map(|row| row.id.as_str());
    if let (Some(id), Some(current)) = (task_id, plan.as_ref())
        && server.settings().plan_enabled
        && current.version < jeeves_agent::plan::MAX_VERSIONS
    {
        let labels: Vec<String> = acceptance.iter().map(|item| item.label()).collect();
        let title = task
            .as_ref()
            .map(|row| row.title.as_str())
            .unwrap_or("this task");
        let goal = task.as_ref().and_then(|row| row.goal_condition.as_deref());
        match jeeves_agent::plan::make(
            resolved,
            title,
            goal,
            &labels,
            Some(reason),
            current.version + 1,
        )
        .await
        {
            Ok(revised) => match record(&server.steps, id, &revised).await {
                Ok(()) => {
                    eprintln!("(jeeves) task {id} moved to plan v{}", revised.version);
                    plan = Some(revised);
                }
                Err(why) => eprintln!(
                    "(jeeves) revised plan not committed; keeping the previous version: {why}"
                ),
            },
            Err(why) => {
                eprintln!("(jeeves) re-planning failed (continuing with the old plan): {why}")
            }
        }
    }
    plan
}

/// Commit the complete recovery snapshot and readable step rows together.
pub(crate) async fn record(steps: &Steps, task_id: &str, plan: &Plan) -> Result<(), String> {
    steps
        .plans()
        .save(task_id, plan.version, &plan.steps)
        .await
        .map_err(|e| e.to_string())
}

/// Legacy partial step rows are deliberately not treated as complete snapshots.
pub(crate) async fn restore(steps: &Steps, task_id: &str) -> Result<Option<Plan>, String> {
    steps
        .plans()
        .latest(task_id)
        .await
        .map(|row| row.map(|(version, steps)| Plan { version, steps }))
        .map_err(|e| e.to_string())
}

#[cfg(test)]
#[path = "plan_tests.rs"]
mod tests;
