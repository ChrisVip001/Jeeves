//! Decide whether a measured round can settle or requires further work.
use super::{Action, Progress, RoundHost, RoundOutput, TaskDecision, TaskRounds};
use jeeves_state::{Events, Tasks};

pub(super) async fn assess<H: RoundHost>(
    ctx: &TaskRounds<'_>,
    host: &mut H,
    full: &H::Output,
    checks: &[jeeves_verification::verify::CheckResult],
    observation: &jeeves_verification::observe::Observation,
    progress: &mut Progress,
    round_no: i32,
) -> Action {
    let task = ctx.task;
    let task_id = task.map(|t| t.id.as_str());
    let run_id = ctx.run_id;
    let max_rounds = ctx.max_rounds;
    let goal_rounds = round_no;
    let result = full.result();
    let mut goal_condition = task.and_then(|t| t.goal_condition.clone());
    if result.interrupted {
        eprintln!("(jeeves) interrupted; the goal loop stops at this round");
        return Action::Stop(
            TaskDecision::NeedsAttention(
                "Interrupted by the user; the task stays where it is".to_string(),
            ),
            Some("interrupted".to_string()),
        );
    }

    if let Some(id) = task_id {
        match Tasks::new(ctx.pool.clone()).get(id).await {
            Ok(Some(fresh)) => {
                goal_condition = fresh.goal_condition.clone();
                if let Err(over) = crate::contract::budget_remaining(&fresh) {
                    eprintln!("(jeeves) task {id} stopped on its budget: {over}");
                    if let Err(e) = Events::new(ctx.pool.clone())
                        .append(id, run_id, "budget", Some(&over))
                        .await
                    {
                        eprintln!("(jeeves) budget event not recorded: {e}");
                    }
                    return Action::Stop(
                        TaskDecision::NeedsAttention(over),
                        Some("over-budget".to_string()),
                    );
                }
            }
            Ok(None) => {
                return Action::Stop(
                    TaskDecision::NeedsAttention("Task disappeared during execution".into()),
                    Some("task-unavailable".into()),
                );
            }
            Err(e) => {
                return Action::Stop(
                    TaskDecision::NeedsAttention(format!("Cannot verify task budget: {e}")),
                    Some("budget-unavailable".into()),
                );
            }
        }
    }

    if result.stop_reason == jeeves_provider::StopReason::UncertainEffect {
        return Action::Stop(
            TaskDecision::NeedsAttention(
                "Tool outcome unknown; reconcile external state before continuing".into(),
            ),
            Some("unknown-effect".into()),
        );
    }

    if let Some(task) = task {
        match jeeves_state::Jobs::new(ctx.pool.clone())
            .for_task(&task.id)
            .await
        {
            Ok(jobs) if jobs.iter().any(|job| job.status == "running") => {
                eprintln!("(jeeves) task {} is waiting for background jobs", task.id);
                return Action::Stop(
                    TaskDecision::WaitingForJobs(
                        jobs.into_iter()
                            .filter(|job| job.status == "running")
                            .map(|job| job.id)
                            .collect(),
                    ),
                    Some("waiting-jobs".into()),
                );
            }
            Ok(jobs)
                if ctx.worktree
                    && jobs.iter().any(|job| {
                        job.run_id.as_deref() == run_id
                            && matches!(job.status.as_str(), "failed" | "interrupted" | "killed")
                    }) =>
            {
                return Action::Stop(TaskDecision::NeedsAttention("Coding executor did not settle successfully; review the job and worktree before continuing".into()), Some("coding-job-review".into()));
            }
            Ok(_) => {}
            Err(e) => {
                return Action::Stop(
                    TaskDecision::NeedsAttention(format!("Cannot verify background jobs: {e}")),
                    Some("jobs-unavailable".into()),
                );
            }
        }
    }

    if let Some(task) = task {
        let inputs = jeeves_state::external_waits::ExternalWaits::new(ctx.pool.clone());
        match inputs.awaiting(&task.id, run_id).await {
            Ok(Some(input)) => match inputs.expired(&task.id).await {
                Ok(false) => {
                    return Action::Stop(
                        TaskDecision::WaitingForInput(input.condition_id),
                        Some("waiting-input".into()),
                    );
                }
                Ok(true) => {
                    return Action::Stop(
                        TaskDecision::NeedsAttention(
                            "Expected input did not arrive before its deadline".into(),
                        ),
                        Some("input-expired".into()),
                    );
                }
                Err(error) => {
                    return Action::Stop(
                        TaskDecision::NeedsAttention(format!(
                            "Cannot verify task input deadline: {error}"
                        )),
                        Some("input-unavailable".into()),
                    );
                }
            },
            Ok(None) => (),
            Err(error) => {
                return Action::Stop(
                    TaskDecision::NeedsAttention(format!(
                        "Cannot verify task input condition: {error}"
                    )),
                    Some("input-unavailable".into()),
                );
            }
        }
    }

    if task.is_some()
        && let Some(Err(reason)) = full.research()
    {
        return Action::Stop(
            TaskDecision::NeedsAttention(reason.into()),
            Some("research-evidence-incomplete".into()),
        );
    }
    let response_limit = if let Some(reason) = result.stop_detail.as_deref() {
        Some(reason)
    } else if result.token_budget_reached && task.is_some() {
        Some("The turn reached its token budget")
    } else {
        match result.stop_reason {
            jeeves_provider::StopReason::MaxTokens => Some("Model output reached its token limit"),
            jeeves_provider::StopReason::EndTurn => None,
            _ if task.is_some() => Some("Model stopped without a completed response"),
            _ => None,
        }
    };
    if let Some(limit) = response_limit {
        return Action::Stop(
            TaskDecision::NeedsAttention(format!("{limit}. Task completion is not verified.")),
            Some("response-limit".into()),
        );
    }

    let worked = observation.steps.iter().any(|step| step.ok)
        || result.tool_calls.iter().any(|call| call.ok());
    if let Some(reason) = jeeves_verification::verify::failure_summary(checks) {
        let who = task_id.unwrap_or("(no task)");
        if progress.stalled(&reason, worked) {
            let reason = format!("No progress after {round_no} rounds: {reason}");
            eprintln!("(jeeves) task {who} stalled at acceptance: {reason}");
            return Action::Stop(TaskDecision::NeedsAttention(reason), Some("stalled".into()));
        }
        if round_no >= max_rounds {
            let reason = format!("{reason} (after {round_no} rounds it still has not passed)");
            eprintln!("(jeeves) task {who} stopped at acceptance: {reason}");
            return Action::Stop(
                TaskDecision::NeedsAttention(reason),
                Some("verify-failed".to_string()),
            );
        }
        eprintln!("(jeeves) task {who} failed acceptance on round {round_no}: {reason}");
        return Action::Correct(reason);
    }

    if let Some(contradiction) = observation.contradictions().first() {
        eprintln!(
            "(jeeves) task {} stopped on a contradiction: {contradiction}",
            task_id.unwrap_or("(no task)")
        );
        return Action::Stop(
            TaskDecision::NeedsAttention(contradiction.clone()),
            Some("contradiction".to_string()),
        );
    }

    if full.research().is_none()
        && goal_condition.is_none()
        && checks.is_empty()
        && worked
        && !progress.self_checked
        && round_no < max_rounds
        && let Some(id) = task_id
    {
        progress.self_checked = true;
        eprintln!("(jeeves) task {id}: one self-check round before delivery");
        return Action::SelfCheck;
    }

    let Some(condition) = &goal_condition else {
        return Action::Stop(
            TaskDecision::Done,
            if checks.is_empty() {
                None
            } else {
                Some("verified".to_string())
            },
        );
    };

    let transcript = crate::judge::judge_transcript(ctx.pool, ctx.session, &result.reply).await;
    let judgement = match crate::judge::judge(ctx.judge, condition, &transcript).await {
        Ok(judgement) => judgement,
        Err(why) => {
            host.goal(goal_rounds, "blocked", &why);
            eprintln!("(jeeves) goal loop stopped: {why}");
            return Action::Stop(
                TaskDecision::NeedsAttention(format!("Judge failure: {why}")),
                Some("blocked".to_string()),
            );
        }
    };

    if judgement.ok {
        host.goal(goal_rounds, "satisfied", &judgement.reason);
        return Action::Stop(TaskDecision::Done, Some("satisfied".to_string()));
    }
    if judgement.impossible {
        host.goal(goal_rounds, "impossible", &judgement.reason);
        return Action::Stop(
            TaskDecision::Failed(judgement.reason),
            Some("impossible".to_string()),
        );
    }
    if progress.stalled(&judgement.reason, worked) {
        let reason = format!("No progress after {round_no} rounds: {}", judgement.reason);
        host.goal(goal_rounds, "stalled", &reason);
        eprintln!("(jeeves) goal loop stalled: {reason}");
        return Action::Stop(TaskDecision::NeedsAttention(reason), Some("stalled".into()));
    }
    if round_no >= max_rounds {
        let reason = format!(
            "After {max_rounds} more rounds the goal is still unmet: {}",
            judgement.reason
        );
        host.goal(goal_rounds, "round-limit", &reason);
        return Action::Stop(
            TaskDecision::Failed(reason),
            Some("round-limit".to_string()),
        );
    }

    host.goal(goal_rounds, "continuing", &judgement.reason);
    eprintln!(
        "(jeeves) goal loop round {goal_rounds} of {max_rounds}: {}",
        judgement.reason
    );
    Action::Continue(judgement.reason)
}
