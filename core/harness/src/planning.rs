//! Persisted execution-plan loading and bounded revision.

use jeeves_model::Resolved;
pub use jeeves_planner::Plan;
use jeeves_state::{Steps, TaskRow};

pub fn with_plan(mut message: String, plan: Option<&Plan>) -> String {
    if let Some(plan) = plan {
        message.push_str("\n\n");
        message.push_str(&plan.brief());
    }
    message
}

pub async fn load_plan(
    steps_store: &Steps,
    settings: &jeeves_config::Settings,
    resolved: &Resolved,
    task: Option<&TaskRow>,
    acceptance: &[jeeves_verify::verify::Acceptance],
) -> Option<jeeves_planner::Plan> {
    let mut plan = None;
    if let Some(row) = task {
        match restore(steps_store, &row.id).await {
            Ok(saved) => {
                plan = saved;
                let policy = settings.planner();
                if plan.is_none() && policy == jeeves_config::profile::Planner::Constrained {
                    let mut steps: Vec<_> = acceptance.iter().map(|check| check.label()).collect();
                    if steps.is_empty() {
                        steps.push(
                            row.goal_condition
                                .clone()
                                .unwrap_or_else(|| row.title.clone()),
                        );
                    }
                    let made = Plan { version: 1, steps };
                    match record(steps_store, &row.id, &made).await {
                        Ok(()) => plan = Some(made),
                        Err(error) => {
                            eprintln!("(jeeves) constrained plan could not be saved: {error}")
                        }
                    }
                }
                if plan.is_none()
                    && policy == jeeves_config::profile::Planner::Adaptive
                    && (settings.plan_enabled || acceptance.len() > 1)
                {
                    let labels: Vec<String> = acceptance.iter().map(|item| item.label()).collect();
                    match jeeves_planner::make(
                        resolved,
                        &row.title,
                        row.goal_condition.as_deref(),
                        &labels,
                        None,
                        1,
                    )
                    .await
                    {
                        Ok(made) => match record(steps_store, &row.id, &made).await {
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
    acceptance: &[jeeves_verify::verify::Acceptance],
    mut plan: Option<jeeves_planner::Plan>,
    reason: &str,
) -> Option<jeeves_planner::Plan> {
    let task = ledger.task;
    let task_id = task.map(|row| row.id.as_str());
    if let (Some(id), Some(current)) = (task_id, plan.as_ref())
        && enabled
        && current.version < jeeves_planner::MAX_VERSIONS
    {
        let labels: Vec<String> = acceptance.iter().map(|item| item.label()).collect();
        let title = task
            .as_ref()
            .map(|row| row.title.as_str())
            .unwrap_or("this task");
        let goal = task.as_ref().and_then(|row| row.goal_condition.as_deref());
        match jeeves_planner::make(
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

#[cfg(test)]
mod tests {
    use super::{self as plan, Plan};
    use jeeves_state::Steps;

    #[tokio::test]
    async fn a_failed_plan_commit_leaves_no_partial_plan() {
        let home = tempfile::tempdir().unwrap();
        let pool = jeeves_state::open(&home.path().join("state.db"))
            .await
            .unwrap();
        sqlx::query("CREATE TRIGGER fail_plan BEFORE INSERT ON task_steps WHEN NEW.kind='plan' AND NEW.seq=2 BEGIN SELECT RAISE(FAIL, 'injected'); END").execute(&pool).await.unwrap();
        let steps = Steps::new(pool);
        let saved = plan::record(
            &steps,
            "task",
            &Plan {
                version: 1,
                steps: vec!["one".into(), "two".into()],
            },
        )
        .await;
        assert!(saved.is_err());
        assert!(plan::restore(&steps, "task").await.unwrap().is_none());
        assert!(
            steps.list_plan("task").await.unwrap().is_empty(),
            "a partial plan cannot be recovered safely"
        );
    }

    #[tokio::test]
    async fn complete_versions_survive_reopen_and_cannot_be_rewritten() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("state.db");
        let pool = jeeves_state::open(&path).await.unwrap();
        let steps = Steps::new(pool.clone());
        let first = Plan {
            version: 1,
            steps: vec!["one".into(), "two".into()],
        };
        plan::record(&steps, "task", &first).await.unwrap();
        plan::record(&steps, "task", &first).await.unwrap();
        let revised = Plan {
            version: 2,
            steps: vec!["revised".into()],
        };
        plan::record(&steps, "task", &revised).await.unwrap();
        assert!(
            plan::record(
                &steps,
                "task",
                &Plan {
                    version: 2,
                    steps: vec!["different".into()]
                }
            )
            .await
            .is_err()
        );
        pool.close().await;
        let reopened = Steps::new(jeeves_state::open(&path).await.unwrap());
        assert_eq!(
            plan::restore(&reopened, "task").await.unwrap(),
            Some(revised)
        );
        assert!(plan::restore(&reopened, "other").await.unwrap().is_none());
        assert_eq!(reopened.list_plan("task").await.unwrap().len(), 3);
    }
}
