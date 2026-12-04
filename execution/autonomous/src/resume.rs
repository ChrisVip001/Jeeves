//! Startup reconciliation and checkpoint recovery shared by every host.
use crate::turn_driver::{DriveTask, drive_task};
use crate::turn_execution::{TurnExecutionHost, full_turn};
use crate::turn_finalize::finalize_turn;
use crate::turn_initial::{InitialExecution, restore};
use crate::turn_lifecycle::{TurnGuard, checkpoint_outlet, fail_turn};
use jeeves_protocol::{ServerNotification, TurnResumedNotification, TurnStartedNotification};
use jeeves_runtime::events::EventOutlet;
use jeeves_runtime::turn_context::TurnFrame;
use jeeves_runtime::{
    resume_timing::{age_minutes, humanize},
    turn_host::LiveTurn,
    turn_host::ResumeHost,
    turn_state::FinishedTurn,
};
use jeeves_state::CheckpointRow;
use std::sync::Arc;

pub fn schedule_resume<H: ResumeHost + TurnExecutionHost>(
    host: &H,
    sink: &dyn EventOutlet,
    row: CheckpointRow,
) {
    host.schedule_resume(sink, row);
}

pub async fn resume_turn<H: ResumeHost + TurnExecutionHost + Clone>(
    host: &H,
    sink: &dyn EventOutlet,
    row: CheckpointRow,
    waiting: Option<jeeves_runtime::waits::Wake>,
) -> bool {
    let owner = match jeeves_runtime::lifecycle::recovery_owner(host.pool(), &row).await {
        Ok(owner) => owner,
        Err(error) => {
            if row.run_id.is_none() {
                jeeves_runtime::contract::stop_recovery(host, sink, &row, &error.to_string()).await;
            } else {
                eprintln!("(jeeves) recovery stopped for {}: {error}", row.turn_id);
            }
            return false;
        }
    };
    let mut row = row;
    let receipts = match host.evidence_receipts(&row).await {
        Ok(receipts) => receipts,
        Err(error) => {
            jeeves_runtime::contract::stop_recovery(host, sink, &row, &format!("{error:#}")).await;
            return false;
        }
    };
    let messages = match jeeves_runtime::restore::messages(host.pool(), &mut row, &receipts).await {
        Ok(messages) => messages,
        Err(error) => {
            jeeves_runtime::contract::stop_recovery(host, sink, &row, &format!("{error:#}")).await;
            return false;
        }
    };
    let mut usage = match jeeves_runtime::contract::checkpoint_usage(&row.usage_json) {
        Ok(usage) => usage,
        Err(error) => {
            jeeves_runtime::contract::stop_recovery(host, sink, &row, &error.to_string()).await;
            return false;
        }
    };
    let resolved: jeeves_model::Resolved = match host.resolved() {
        Some(resolved) => resolved,
        None => {
            if row.round_id.is_some()
                && let Err(error) =
                    jeeves_runtime::contract::charge_checkpoint(host.pool(), &row, usage).await
            {
                jeeves_runtime::contract::stop_recovery(
                    host,
                    sink,
                    &row,
                    &format!("Checkpoint usage could not be charged: {error}"),
                )
                .await;
                return false;
            }
            eprintln!(
                "(jeeves) keeping checkpoint {} for now: no model is configured; it resumes at the next start once there is one",
                row.turn_id
            );
            return false;
        }
    };
    let session_id = row.session_id.clone();
    let turn_id = row.turn_id.clone();

    if row.round_id.is_none() && owner.as_ref().is_some_and(|run| run.rounds > 0) {
        let reason =
            "Legacy checkpoint has no round accounting identity; review spend before resuming";
        jeeves_runtime::contract::stop_recovery(host, sink, &row, reason).await;
        return false;
    }
    let task = match owner {
        Some(run) => match host.tasks().get(&run.task_id).await {
            Ok(Some(task)) if task.status.is_open() => Some(task),
            _ => {
                eprintln!(
                    "(jeeves) resume stopped: the task of run {} is unavailable",
                    run.id
                );
                return false;
            }
        },
        None => None,
    };
    let background_lock = match &task {
        Some(task) => match jeeves_state::dispatch::TaskDispatch::new(host.pool().clone())
            .get(&task.id)
            .await
        {
            Ok(Some(_)) => Some(jeeves_runtime::task_host::TaskHost::session_write_lock(
                host,
                "background-task-worker",
            )),
            Ok(None) => None,
            Err(error) => {
                eprintln!("(jeeves) cannot read recovered task dispatch: {error}");
                return false;
            }
        },
        None => None,
    };
    let _background_guard = match &background_lock {
        Some(lock) => Some(lock.lock().await),
        None => None,
    };
    let (interrupt, steering): LiveTurn =
        match host.reserve_durable_turn(&turn_id, &session_id).await {
            Ok(pair) => pair,
            Err(reason) => {
                eprintln!("(jeeves) checkpoint {turn_id} remains open: {reason}");
                return false;
            }
        };
    let _guard = TurnGuard {
        host,
        turn_id: turn_id.clone(),
        session_id: session_id.clone(),
    };

    let control = task.as_ref().map(|task| {
        jeeves_runtime::task_host::TaskHost::session_write_lock(
            host,
            &format!("task-control:{}", task.id),
        )
    });
    let control_guard = match control.as_ref() {
        Some(lock) => Some(lock.lock().await),
        None => None,
    };
    if let Some(task) = &task {
        let expected = waiting
            .as_ref()
            .map(jeeves_runtime::waits::Wake::checkpoint_status)
            .unwrap_or("open");
        let held = match host.browser_hold(&task.id).await {
            Ok(held) => held,
            Err(error) => {
                eprintln!("(jeeves) browser hold could not be verified: {error}");
                return false;
            }
        };
        if let Err(error) =
            jeeves_runtime::lifecycle::check_owner(host.pool(), &row, &task.id, expected, held)
                .await
        {
            eprintln!("(jeeves) recovery stopped: {error}");
            jeeves_runtime::task_host::notify(sink, task, Some(&error.to_string()));
            return false;
        }
    }
    let saved = match host.binding_load(row.run_id.as_deref()).await {
        Ok(saved) => saved,
        Err(error) => {
            jeeves_runtime::contract::stop_recovery(host, sink, &row, &error.to_string()).await;
            return false;
        }
    };
    let resolved = match saved.as_deref() {
        Some(json) => match host.binding_resolve(json, &resolved) {
            Ok(resolved) => resolved,
            Err(error) => {
                jeeves_runtime::contract::stop_recovery(host, sink, &row, &error.to_string()).await;
                return false;
            }
        },
        None => resolved,
    };
    let acceptance = if let Some(task) = &task {
        let admission = match jeeves_runtime::contract::charge_checkpoint(host.pool(), &row, usage)
            .await
        {
            Ok(()) => match host.tasks().get(&task.id).await {
                Ok(Some(current)) => jeeves_runtime::contract::admit(host, sink, &current).await,
                _ => Err(jeeves_protocol::ErrorObject {
                    code: jeeves_protocol::codes::INVALID_PARAMS,
                    message: "Recovered task is unavailable".into(),
                    data: None,
                }),
            },
            Err(error) => Err(jeeves_protocol::ErrorObject {
                code: jeeves_protocol::codes::INTERNAL_ERROR,
                message: format!("Checkpoint usage could not be charged: {error}"),
                data: None,
            }),
        };
        match admission {
            Ok(acceptance) => acceptance,
            Err(error) => {
                jeeves_runtime::contract::stop_recovery(host, sink, &row, &error.message).await;
                return false;
            }
        }
    } else {
        Vec::new()
    };
    let worktree = jeeves_runtime::task_worktree::owned(&host.home(), task.as_ref());
    let preparation = match row.start_input_json.as_deref() {
        Some(encoded) => match restore(host, &row, encoded, &messages, worktree.as_deref()).await {
            Ok(input) => Some(input),
            Err(error) => {
                jeeves_runtime::contract::stop_recovery(host, sink, &row, &error.to_string()).await;
                return false;
            }
        },
        None => None,
    };
    if let Some(wait) = &waiting
        && let Err(error) = wait.claim(host.pool(), &row.messages_json).await
    {
        eprintln!("(jeeves) durable wait could not be claimed: {error}");
        return false;
    }
    let run_id = row.run_id.clone();
    let round_no = row.round_no.unwrap_or_else(|| {
        task.as_ref()
            .map(|task| task.rounds_used.max(1))
            .unwrap_or(1)
    });
    let round_id = row
        .round_id
        .clone()
        .unwrap_or_else(|| format!("legacy:{}", row.turn_id));
    let wall_offset_ms = match run_id.as_deref() {
        Some(id) => match host.runs().round_account(id, &round_id).await {
            Ok(account) => {
                usage.input_tokens = usage.input_tokens.max(account.tokens_in);
                usage.output_tokens = usage.output_tokens.max(account.tokens_out);
                account.wall_ms
            }
            Err(error) => {
                jeeves_runtime::contract::stop_recovery(
                    host,
                    sink,
                    &row,
                    &format!("Cannot read recovered round accounting: {error}"),
                )
                .await;
                return false;
            }
        },
        None => 0,
    };
    let plan = match &task {
        Some(task) => match jeeves_harness::planning::restore(&host.steps(), &task.id).await {
            Ok(plan) => plan,
            Err(error) => {
                jeeves_runtime::contract::stop_recovery(
                    host,
                    sink,
                    &row,
                    &format!("Cannot restore task plan: {error}"),
                )
                .await;
                return false;
            }
        },
        None => None,
    };
    if let Some(task) = &task {
        if let Err(error) = jeeves_runtime::lifecycle::resume(host.pool(), &task.id, &row).await {
            jeeves_runtime::contract::stop_recovery(
                host,
                sink,
                &row,
                &format!("Recovered task activation failed: {error}"),
            )
            .await;
            return false;
        }
        if let Ok(Some(current)) = host.tasks().get(&task.id).await {
            jeeves_runtime::task_host::notify(sink, &current, Some("turn resumed"));
        }
    }
    if let Some((input, cwd)) = preparation {
        drop(control_guard);
        for amendment in messages {
            steering
                .lock()
                .expect("steering lock")
                .push(amendment.text());
        }
        let frame = TurnFrame {
            interaction_tool: None,
            session_id: &session_id,
            turn_id: &turn_id,
            sink,
            interrupt: Some(interrupt),
            worktree,
            turn_cwd: cwd,
            local_sources: None,
            tool_limits: Arc::new(jeeves_tools::web::TurnLimits::with_sources(
                host.settings().search_max_per_turn,
                host.settings().search_bing,
                host.settings().search_ddg,
                host.settings().public_dns,
            )),
            resume: None,
            steering: Some(steering),
            checkpoint: Some(checkpoint_outlet(
                host,
                sink,
                &turn_id,
                &session_id,
                &row.user_message,
                run_id.as_deref(),
                1,
            )),
        };
        let execution = InitialExecution::new(
            &row.user_message,
            input,
            task,
            acceptance,
            run_id,
            frame,
            true,
            std::time::Instant::now(),
        );
        return match Box::pin(execution.execute(host, resolved)).await {
            Ok(_) => true,
            Err(error) => {
                eprintln!(
                    "(jeeves) recovered task preparation stopped: {}",
                    error.message
                );
                false
            }
        };
    }
    if let Err(error) = host
        .receipt_started(
            sink,
            TurnStartedNotification {
                turn_id: turn_id.clone(),
                session_id: session_id.clone(),
                user_message: row.user_message.clone(),
                ts: chrono::Local::now().to_rfc3339(),
            },
        )
        .await
    {
        eprintln!(
            "(jeeves) cannot record resumed interaction: {}",
            error.message
        );
        return false;
    }
    sink.notification(ServerNotification::TurnResumed(TurnResumedNotification {
        turn_id: turn_id.clone(),
        session_id: session_id.clone(),
        from_iterations: row.iterations,
        reason: "reconcile: crash recovery".to_string(),
    }));

    drop(control_guard);

    let started = std::time::Instant::now();
    let cwd = task
        .as_ref()
        .and_then(|task| task.cwd.as_deref())
        .map(std::path::PathBuf::from);
    let frame = TurnFrame {
        interaction_tool: None,
        session_id: &session_id,
        turn_id: &turn_id,
        sink,
        interrupt: Some(interrupt.clone()),
        worktree,
        turn_cwd: cwd,
        local_sources: None,
        tool_limits: Arc::new(jeeves_tools::web::TurnLimits::with_sources(
            host.settings().search_max_per_turn,
            host.settings().search_bing,
            host.settings().search_ddg,
            host.settings().public_dns,
        )),
        resume: Some(jeeves_loop::Resume {
            operation_step: row.operation_step,
            round_id: round_id.clone(),
            messages,
            completed_iterations: row.iterations,
            usage,
        }),
        checkpoint: Some(checkpoint_outlet(
            host,
            sink,
            &turn_id,
            &session_id,
            &row.user_message,
            run_id.as_deref(),
            round_no,
        )),
        steering: Some(steering.clone()),
    };
    match full_turn(
        host,
        &resolved,
        &row.user_message,
        None,
        Vec::new(),
        frame.clone(),
        None,
    )
    .await
    {
        Ok(full) => {
            let driven = drive_task(
                DriveTask {
                    host,
                    resolved: &resolved,
                    task: task.clone(),
                    assignment: &row.user_message,
                    run_id: run_id.clone(),
                    frame: TurnFrame {
                        resume: None,
                        ..frame
                    },
                    plan,
                    round_no,
                    max_rounds: task
                        .as_ref()
                        .map(|task| task.max_rounds.max(1))
                        .unwrap_or(1),
                    started,
                    wall_offset_ms,
                },
                full,
            )
            .await;
            let driven = match driven {
                Ok(driven) => driven,
                Err(error) => {
                    eprintln!("(jeeves) recovered task driver failed: {}", error.message);
                    return false;
                }
            };
            let full = driven.full;
            let outcome = finalize_turn(
                host,
                sink,
                FinishedTurn {
                    recovered: true,
                    session_id,
                    turn_id,
                    user_message: &row.user_message,
                    resolved: &resolved,
                    result: full.result,
                    route_reason: None,
                    retries: 0,
                    goal_status: driven.goal_status,
                    goal_rounds: driven.round_no,
                    history: full.history,
                    started,
                    run_id,
                    decision: task.as_ref().map(|_| driven.decision),
                },
            )
            .await;
            if let Err(error) = outcome {
                eprintln!(
                    "(jeeves) the wrap-up of the resumed turn failed: {}",
                    error.message
                );
            }
        }
        Err(error) => {
            fail_turn(
                host,
                sink,
                &turn_id,
                run_id.as_deref(),
                task.as_ref().map(|task| task.id.as_str()),
                &error.message,
            )
            .await;
            eprintln!("(jeeves) resumed turn failed: {}", error.message);
        }
    }
    true
}

pub async fn reconcile<H: ResumeHost + TurnExecutionHost + Clone>(
    host: &H,
    sink: &dyn EventOutlet,
) {
    if let Err(error) = host.usage().charge_pending(None, None).await {
        eprintln!("(jeeves) cannot recover reported model usage; recovery stopped: {error}");
        return;
    }
    let work = match host.checkpoints().recovery_plan().await {
        Ok(rows) => rows,
        Err(error) => {
            eprintln!(
                "(jeeves) checkpoint reconciliation could not read the database (nothing resumes, startup is not blocked): {error}"
            );
            return;
        }
    };
    for task in work.documents {
        host.document_kick(sink, &task);
    }
    let max_age = host.settings().resume_max_age_minutes;
    let now = chrono::Utc::now().naive_utc();
    let clocks = jeeves_state::schedule_completions::ScheduleCompletions::new(host.pool().clone());
    for row in work.turns {
        if let Err(reason) =
            jeeves_harness::measurement::restore_observation(host.pool(), &row).await
        {
            jeeves_runtime::contract::stop_recovery(host, sink, &row, &reason).await;
            continue;
        }
        match clocks
            .owns_checkpoint(&row.turn_id, &row.session_id, &row.user_message)
            .await
        {
            Ok(true) => {
                jeeves_runtime::contract::stop_recovery(
                    host,
                    sink,
                    &row,
                    "Interrupted clock occurrence. Reconcile the schedule before starting another model turn.",
                )
                .await;
                continue;
            }
            Err(error) => {
                eprintln!("(jeeves) cannot verify clock checkpoint ownership: {error}");
                continue;
            }
            Ok(false) => {}
        }
        if row.run_id.is_some() && row.round_id.is_some() {
            let charged = match jeeves_runtime::contract::checkpoint_usage(&row.usage_json) {
                Ok(usage) => {
                    jeeves_runtime::contract::charge_checkpoint(host.pool(), &row, usage).await
                }
                Err(error) => Err(error),
            };
            if let Err(error) = charged {
                jeeves_runtime::contract::stop_recovery(
                    host,
                    sink,
                    &row,
                    &format!("Checkpoint usage could not be charged: {error}"),
                )
                .await;
                continue;
            }
        }
        if let Some(age) = age_minutes(&row.updated_at, now)
            && max_age > 0
            && age > i64::from(max_age)
        {
            match jeeves_runtime::restore::expire_stale(host.pool(), &row).await {
                Ok(false) => {}
                Ok(true) => {
                    eprintln!(
                        "(jeeves) skipped automatic recovery of {} at age {} (limit {})",
                        row.turn_id,
                        humanize(age),
                        humanize(i64::from(max_age))
                    );
                    continue;
                }
                Err(error) => {
                    jeeves_runtime::contract::stop_recovery(host, sink, &row, &error.to_string())
                        .await;
                    continue;
                }
            }
        }
        eprintln!(
            "(jeeves) reconcile: found unfinished turn {} ({} rounds done), resuming automatically",
            row.turn_id, row.iterations
        );
        let host = host.clone();
        let sink = sink.clone_box();
        tokio::spawn(async move {
            resume_turn(&host, sink.as_ref(), row, None).await;
        });
    }
}
