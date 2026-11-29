//! Decide whether a measured round can settle or requires further work.
use super::{Action, Progress, RoundHost, RoundOutput, TaskDecision, TaskRounds};
use crate::round_ledger::PendingInput;

pub(super) async fn assess<H: RoundHost>(
    ctx: &TaskRounds<'_>,
    host: &mut H,
    full: &H::Output,
    checks: &[crate::verification::verify::CheckResult],
    observation: &crate::verification::observe::Observation,
    progress: &mut Progress,
    round_no: i32,
) -> Action {
    let task = ctx.ledger.task;
    let task_id = task.map(|t| t.id.as_str());
    let run_id = ctx.ledger.run_id;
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
        match ctx.ledger.current_task(id).await {
            Ok(Some(fresh)) => {
                goal_condition = fresh.goal_condition.clone();
                if let Err(over) = crate::contract::budget_remaining(&fresh) {
                    eprintln!("(jeeves) task {id} stopped on its budget: {over}");
                    if let Err(e) = ctx.ledger.record_budget_stop(id, &over).await {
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

    if result.stop_reason == jeeves_infra::provider::StopReason::UncertainEffect {
        return Action::Stop(
            TaskDecision::NeedsAttention(
                "Tool outcome unknown; reconcile external state before continuing".into(),
            ),
            Some("unknown-effect".into()),
        );
    }

    if let Some(task) = task {
        match ctx.ledger.jobs(&task.id).await {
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
        match ctx.ledger.pending_input(&task.id).await {
            Ok(Some(PendingInput::Waiting(condition))) => {
                return Action::Stop(
                    TaskDecision::WaitingForInput(condition),
                    Some("waiting-input".into()),
                );
            }
            Ok(Some(PendingInput::Expired)) => {
                return Action::Stop(
                    TaskDecision::NeedsAttention(
                        "Expected input did not arrive before its deadline".into(),
                    ),
                    Some("input-expired".into()),
                );
            }
            Ok(None) => (),
            Err(reason) => {
                return Action::Stop(
                    TaskDecision::NeedsAttention(reason),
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
            jeeves_infra::provider::StopReason::MaxTokens => {
                Some("Model output reached its token limit")
            }
            jeeves_infra::provider::StopReason::EndTurn => None,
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
    if let Some(reason) = crate::verification::verify::failure_summary(checks) {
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

    let judgement = async {
        let history = ctx
            .ledger
            .recent_history()
            .await
            .map_err(|e| format!("Cannot read goal history: {e}"))?;
        let revisions = ctx
            .ledger
            .revisions()
            .await
            .map_err(|e| format!("Cannot read goal revisions: {e}"))?;
        let transcript =
            crate::judge::judge_transcript(ctx.assignment, &revisions, &history, &result.reply)?;
        crate::judge::judge(ctx.judge, condition, &transcript)
            .await
            .map_err(|why| format!("Judge failure: {why}"))
    }
    .await;
    let judgement = match judgement {
        Ok(judgement) => judgement,
        Err(why) => {
            host.goal(goal_rounds, "blocked", &why);
            eprintln!("(jeeves) goal loop stopped: {why}");
            return Action::Stop(
                TaskDecision::NeedsAttention(why),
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
