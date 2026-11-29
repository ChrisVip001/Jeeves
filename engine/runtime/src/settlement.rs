//! Terminal and waiting outcomes for a general task. Both hosts publish only after settlement.
use anyhow::{Context, Result};
use jeeves_state::{Checkpoints, RunStatus, Runs, TaskRow, TaskStatus, Tasks};
use sqlx::SqlitePool;

/// What this turn decided about the task it was carrying. The *facts* decided it (acceptance,
/// budget, contradictions); this enum is just the verdict travelling to the one place that
/// writes it down.
#[derive(Debug, Clone)]
pub enum TaskDecision {
    /// Acceptance passed (or there was nothing objective to check) and nothing objected.
    Done,
    /// A machine may not settle this: verification failed, budget spent, side effect unlanded.
    /// The task stays **open** — a human can continue or cancel it.
    NeedsAttention(String),
    WaitingForJobs(Vec<String>),
    WaitingForInput(String),
    /// The loop's own verdict: not achievable, or the round cap was reached.
    Failed(String),
}

pub struct Outcome<'a> {
    pub turn_id: &'a str,
    pub session_id: &'a str,
    pub run_id: Option<&'a str>,
    pub result: &'a crate::agent_loop::LoopResult,
    pub goal_status: Option<&'a str>,
    pub goal_rounds: i32,
    pub decision: Option<TaskDecision>,
    pub paused: bool,
}

pub struct Settlement {
    pub suspended_reason: Option<&'static str>,
    pub carried_task: Option<TaskRow>,
    pub task_reason: Option<String>,
    pub waiting_for_jobs: bool,
    pub input_wait_committed: bool,
}

pub async fn settle(
    pool: &SqlitePool,
    outcome: Outcome<'_>,
    before_delivery: impl Future<Output = ()> + Send,
) -> Result<Settlement> {
    let Outcome {
        turn_id,
        session_id,
        run_id,
        result,
        goal_status,
        goal_rounds,
        decision,
        paused,
    } = outcome;
    let checkpoints = Checkpoints::new(pool.clone());
    let tasks = Tasks::new(pool.clone());
    let runs = Runs::new(pool.clone());
    let carried_task = match run_id {
        Some(id) => {
            let run = runs
                .get(id)
                .await?
                .context("Missing task run at settlement")?;
            anyhow::ensure!(
                run.turn_id.as_deref().unwrap_or(&run.id) == turn_id,
                "Task run belongs to another turn"
            );
            anyhow::ensure!(
                runs.list_by_task(&run.task_id, 1)
                    .await?
                    .first()
                    .is_some_and(|r| r.id == id),
                "Settlement belongs to an older run"
            );
            Some(
                tasks
                    .get(&run.task_id)
                    .await?
                    .context("Missing task at settlement")?,
            )
        }
        None => tasks.by_turn(turn_id).await?,
    };
    let mut task_reason = None;
    let wants_job_wait =
        !paused && !result.interrupted && matches!(decision, Some(TaskDecision::WaitingForJobs(_)));
    let wants_input_wait = !paused
        && !result.interrupted
        && matches!(decision, Some(TaskDecision::WaitingForInput(_)));
    let mut input_wait_committed = false;
    let mut waiting_for_jobs = false;
    let (final_status, suspended_reason) = if paused {
        (
            "suspended",
            Some("Paused; it can resume from the checkpoint"),
        )
    } else if result.interrupted {
        ("abandoned", Some("interrupted by user"))
    } else if result.stop_reason == jeeves_infra::provider::StopReason::UncertainEffect {
        (
            "suspended",
            Some("Tool outcome unknown; reconcile before continuing"),
        )
    } else if wants_job_wait {
        ("waiting_jobs", Some(jeeves_state::waits::JOB_WAIT_REASON))
    } else if wants_input_wait {
        (
            "waiting_input",
            Some(jeeves_state::external_waits::INPUT_WAIT_REASON),
        )
    } else {
        ("done", None)
    };
    if final_status != "done"
        && !wants_job_wait
        && !wants_input_wait
        && let Err(e) = checkpoints.finish(turn_id, final_status).await
    {
        eprintln!("(jeeves) checkpoint close-out not recorded: {e}");
    }

    if let Some(task) = carried_task.as_ref() {
        let human_paused = jeeves_state::human_pauses::HumanPauses::new(pool.clone())
            .is_paused(&task.id)
            .await
            .context("Cannot verify human task control")?;
        let paused = paused
            || human_paused
            || (task.status == TaskStatus::Suspended
                && task.suspend_reason.as_deref() != Some(jeeves_state::waits::JOB_WAIT_REASON));
        let (verdict_reason, run_status) = if task.status == TaskStatus::Cancelled {
            checkpoints.finish(turn_id, "abandoned").await?;
            (
                Some("Cancelled by the user".to_string()),
                RunStatus::Cancelled,
            )
        } else if paused {
            checkpoints.finish(turn_id, "suspended").await?;
            let reason = "Paused; it can resume from the checkpoint";
            tasks.suspend(&task.id, Some(reason)).await?;
            (Some(reason.to_string()), RunStatus::Suspended)
        } else if result.interrupted {
            let reason = "Interrupted by the user; the task stays where it is";
            tasks.suspend(&task.id, Some(reason)).await?;
            (Some(reason.to_string()), RunStatus::Suspended)
        } else {
            match decision {
                Some(TaskDecision::Done) => (None, RunStatus::Completed),
                Some(TaskDecision::WaitingForInput(condition_id)) => {
                    let registered = async {
                        let id = run_id
                            .ok_or_else(|| anyhow::anyhow!("Task has no execution identity"))?;
                        let wait = jeeves_state::external_waits::InputWait {
                            task_id: task.id.clone(),
                            condition_id,
                            run_id: id.into(),
                            turn_id: turn_id.to_owned(),
                            session_id: session_id.to_owned(),
                            state: "waiting".into(),
                        };
                        crate::lifecycle::require_known_messages(&result.messages)?;
                        let messages = serde_json::to_string(&result.messages)?;
                        let usage = serde_json::to_string(&result.usage)?;
                        jeeves_state::external_waits::ExternalWaits::new(pool.clone())
                            .register(
                                &wait,
                                jeeves_state::external_waits::WaitSnapshot {
                                    messages_json: &messages,
                                    usage_json: &usage,
                                    iterations: result.iterations,
                                    round_id: &result.round_id,
                                    round_no: goal_rounds,
                                },
                            )
                            .await
                    }
                    .await;
                    match registered {
                        Ok(()) => {
                            input_wait_committed = true;
                            (
                                Some(jeeves_state::external_waits::INPUT_WAIT_REASON.into()),
                                RunStatus::Waiting,
                            )
                        }
                        Err(error) => {
                            let reason = format!("Cannot persist external input wait: {error}");
                            eprintln!("(jeeves) {reason}");
                            tasks.needs_attention(&task.id, &reason).await?;
                            checkpoints.finish(turn_id, "suspended").await?;
                            (Some(reason), RunStatus::Waiting)
                        }
                    }
                }
                Some(TaskDecision::WaitingForJobs(job_ids)) => {
                    let waits = jeeves_state::waits::JobWaits::new(pool.clone());
                    let registered = match run_id {
                        Some(id) => {
                            waits
                                .register(&task.id, id, turn_id, session_id, &job_ids)
                                .await
                        }
                        None => Err(anyhow::anyhow!("task has no execution identity")),
                    };
                    match registered {
                        Ok(()) => {
                            waiting_for_jobs = true;
                            (
                                Some(jeeves_state::waits::JOB_WAIT_REASON.to_string()),
                                RunStatus::Waiting,
                            )
                        }
                        Err(e) => {
                            let reason = format!("Cannot persist background-job wait: {e}");
                            eprintln!("(jeeves) {reason}");
                            tasks.needs_attention(&task.id, &reason).await?;
                            checkpoints.finish(turn_id, "suspended").await?;
                            (Some(reason), RunStatus::Waiting)
                        }
                    }
                }
                Some(TaskDecision::NeedsAttention(reason)) => {
                    eprintln!("(jeeves) task {} needs your call: {reason}", task.id);
                    tasks.needs_attention(&task.id, &reason).await?;
                    (Some(reason), RunStatus::Waiting)
                }
                Some(TaskDecision::Failed(reason)) => {
                    finish_receipt(
                        pool,
                        &task.id,
                        TaskStatus::Failed,
                        Some(&reason),
                        None,
                        turn_id,
                        run_id,
                    )
                    .await?;
                    (Some(reason), RunStatus::Failed)
                }
                None => match goal_status {
                    Some("satisfied") => (None, RunStatus::Completed),
                    Some(status @ ("impossible" | "round-limit")) => {
                        finish_receipt(
                            pool,
                            &task.id,
                            TaskStatus::Failed,
                            Some(status),
                            None,
                            turn_id,
                            run_id,
                        )
                        .await?;
                        (Some(status.to_string()), RunStatus::Failed)
                    }
                    Some("blocked") => {
                        let reason = "Judge failure; stopped here";
                        tasks.needs_attention(&task.id, reason).await?;
                        (Some(reason.to_string()), RunStatus::Waiting)
                    }
                    Some(_) => {
                        tasks.clear_turn(&task.id).await?;
                        (None, RunStatus::Running)
                    }
                    None => {
                        if task.goal_condition.is_some() {
                            let reason =
                                "The goal did not advance this round; waiting for the next message";
                            tasks.suspend(&task.id, Some(reason)).await?;
                            (Some(reason.to_string()), RunStatus::Suspended)
                        } else {
                            (None, RunStatus::Completed)
                        }
                    }
                },
            }
        };
        if run_status == RunStatus::Completed {
            before_delivery.await;
            finish_receipt(
                pool,
                &task.id,
                TaskStatus::Done,
                None,
                Some(&result.reply),
                turn_id,
                run_id,
            )
            .await?;
        }
        if let Some(run_id) = run_id
            && !matches!(
                run_status,
                RunStatus::Cancelled | RunStatus::Failed | RunStatus::Completed
            )
        {
            runs.close(run_id, run_status, verdict_reason.as_deref())
                .await?;
        }
        if final_status == "done"
            && (run_id.is_none() || matches!(run_status, RunStatus::Waiting | RunStatus::Running))
        {
            checkpoints.finish(turn_id, final_status).await?;
        }
        task_reason = verdict_reason;
    }

    let suspended_reason = suspended_reason.filter(|_| {
        !wants_job_wait && !wants_input_wait || waiting_for_jobs || input_wait_committed
    });
    Ok(Settlement {
        suspended_reason,
        carried_task,
        task_reason,
        waiting_for_jobs,
        input_wait_committed,
    })
}

pub async fn finish_receipt(
    pool: &SqlitePool,
    task_id: &str,
    status: TaskStatus,
    reason: Option<&str>,
    reply: Option<&str>,
    turn_id: &str,
    run_id: Option<&str>,
) -> Result<()> {
    let summary = reply
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(|text| jeeves_infra::provider::truncate_chars(text, 1200));
    let commit=async {
        let mut tx=pool.begin_with("BEGIN IMMEDIATE").await?;
        let stale: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM trigger_executions WHERE wake_key=? AND kind='cron' AND (phase!='executing' OR lease_until<=unixepoch()))")
            .bind(run_id).fetch_one(&mut *tx).await?;
        anyhow::ensure!(!stale, "Expired cron worker cannot settle a task");
        Tasks::finish_run_on(&mut tx,task_id,status,reason,run_id,summary.as_deref()).await?;
        if status==TaskStatus::Done {
            sqlx::query("UPDATE trigger_executions SET completed_reply=? WHERE wake_key=? AND kind='cron' AND phase='executing' AND completed_reply IS NULL")
                .bind(reply.unwrap_or_default()).bind(run_id).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        anyhow::Ok(())
    }.await;
    if let Err(error) = commit {
        let message =
            format!("Task outcome could not be committed; completion is not confirmed: {error}");
        eprintln!("(jeeves) {message}");
        if let Err(error) = Checkpoints::new(pool.clone())
            .review(turn_id, run_id, &message)
            .await
        {
            eprintln!("(jeeves) could not retain the owning execution for review: {error}");
        }
        anyhow::bail!("{message}");
    }
    Ok(())
}
