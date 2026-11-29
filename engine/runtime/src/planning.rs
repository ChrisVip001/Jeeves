//! Persisted execution-plan loading and bounded revision.

pub use crate::agent::plan::Plan;
use jeeves_infra::provider::Resolved;
use jeeves_state::{Steps, TaskRow};

pub fn with_plan(mut message: String, plan: Option<&Plan>) -> String {
    if let Some(plan) = plan {
        message.push_str("\n\n");
        message.push_str(&plan.brief());
    }
    message
}

pub async fn load_plan(
    steps: &Steps,
    enabled: bool,
    resolved: &Resolved,
    task: Option<&TaskRow>,
    acceptance: &[crate::verification::verify::Acceptance],
) -> Option<crate::agent::plan::Plan> {
    let mut plan = None;
    if let Some(row) = task {
        match restore(steps, &row.id).await {
            Ok(saved) => {
                plan = saved;
                if plan.is_none() && enabled {
                    let labels: Vec<String> = acceptance.iter().map(|item| item.label()).collect();
                    match crate::agent::plan::make(
                        resolved,
                        &row.title,
                        row.goal_condition.as_deref(),
                        &labels,
                        None,
                        1,
                    )
                    .await
                    {
                        Ok(made) => match record(steps, &row.id, &made).await {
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

pub(crate) async fn revise_plan(
    ledger: &crate::driver::RoundLedger<'_>,
    enabled: bool,
    resolved: &Resolved,
    acceptance: &[crate::verification::verify::Acceptance],
    mut plan: Option<crate::agent::plan::Plan>,
    reason: &str,
) -> Option<crate::agent::plan::Plan> {
    let task = ledger.task;
    let task_id = task.map(|row| row.id.as_str());
    if let (Some(id), Some(current)) = (task_id, plan.as_ref())
        && enabled
        && current.version < crate::agent::plan::MAX_VERSIONS
    {
        let labels: Vec<String> = acceptance.iter().map(|item| item.label()).collect();
        let title = task
            .as_ref()
            .map(|row| row.title.as_str())
            .unwrap_or("this task");
        let goal = task.as_ref().and_then(|row| row.goal_condition.as_deref());
        match crate::agent::plan::make(
            resolved,
            title,
            goal,
            &labels,
            Some(reason),
            current.version + 1,
        )
        .await
        {
            Ok(revised) => match ledger.save_plan(id, &revised).await {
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
pub async fn record(steps: &Steps, task_id: &str, plan: &Plan) -> Result<(), String> {
    steps
        .plans()
        .save(task_id, plan.version, &plan.steps)
        .await
        .map_err(|e| e.to_string())
}

/// Legacy partial step rows are deliberately not treated as complete snapshots.
pub async fn restore(steps: &Steps, task_id: &str) -> Result<Option<Plan>, String> {
    steps
        .plans()
        .latest(task_id)
        .await
        .map(|row| row.map(|(version, steps)| Plan { version, steps }))
        .map_err(|e| e.to_string())
}
