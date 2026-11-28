//! Startup reconciliation — the crash-recovery half of the long-task engine.
//!
//! A process that died mid-turn leaves its checkpoint `open` in state.db. At startup those
//! turns resume automatically: the human asked for this work by starting the turn, and the
//! goal loop's rule already covers the spirit — continuing is not the model assigning itself
//! work. Finished tools are never re-run; the loop continues from the checkpointed boundary.
//!
//! What is **not** resumed: turns the human interrupted, turns that failed inside their
//! process (resuming a failed model call fails the same way again), and turns older than
//! `JEEVES_RESUME_MAX_AGE` (default one hour) — all three are `abandoned`, each with one line
//! on stderr. New tool executions still pass the approval gate (default-deny) — resuming
//! re-enters approved territory, it never widens it.
//!
//! The age limit is not caution for its own sake. A checkpoint exists for crash recovery,
//! so its honest window is seconds to minutes; a turn left `open` for two days is not "the
//! same turn continued". "Give me today's tech news" answered two days later answers a
//! question nobody is asking any more, and it spends a real model call plus a real fetch to
//! do it. Asking again costs one sentence.

mod evidence;
mod ownership;
mod startup;

pub use startup::reconcile;
#[cfg(test)]
pub(crate) use startup::{age_minutes, humanize};

use jeeves_protocol::{ServerNotification, TurnResumedNotification, TurnStartedNotification};
use jeeves_provider::{Resolved, Usage};
use jeeves_state::CheckpointRow;
use std::sync::Arc;

use crate::turn::{FinishedTurn, TurnFrame, TurnGuard, finalize_turn, full_turn};
use crate::{EventSink, Server};

pub(crate) fn schedule_resume(server: &Server, sink: &EventSink, row: CheckpointRow) {
    let server = server.clone();
    let sink = sink.clone();
    let turn_id = row.turn_id.clone();
    tokio::spawn(async move {
        eprintln!("(jeeves) task resuming from where it paused: turn {turn_id}");
        resume_turn(&server, &sink, row, None).await;
    });
}

/// Continue one checkpointed turn and give it the same accounting as a fresh one.
pub(crate) async fn resume_turn(
    server: &Server,
    sink: &EventSink,
    row: CheckpointRow,
    waiting: Option<crate::wake::Wake>,
) -> bool {
    if row.run_id.is_none() {
        match server.checkpoints.is_chat_turn(&row.turn_id).await {
            Ok(true) => (),
            Ok(false) => {
                crate::task::contract::stop_recovery(server, sink, &row,
                    "Task checkpoint is missing its execution identity; review it before continuing").await;
                return false;
            }
            Err(e) => {
                eprintln!(
                    "(jeeves) cannot verify checkpoint ownership for {}: {e}",
                    row.turn_id
                );
                return false;
            }
        }
    }
    let owner = if let Some(id) = row.run_id.as_deref() {
        match server.runs.get(id).await {
            Ok(Some(run))
                if run.executor == jeeves_engine::lifecycle::TaskExecutor::React
                    && run.turn_id.as_deref().unwrap_or(&run.id) == row.turn_id =>
            {
                Some(run)
            }
            _ => {
                eprintln!(
                    "(jeeves) refusing generic recovery for {}: run ownership does not match",
                    row.turn_id
                );
                return false;
            }
        }
    } else {
        None
    };
    let mut row = row;
    let Some(messages) = evidence::recover_messages(server, sink, &mut row).await else {
        return false;
    };
    let mut usage: Usage = match crate::task::contract::checkpoint_usage(&row.usage_json) {
        Ok(usage) => usage,
        Err(error) => {
            crate::task::contract::stop_recovery(server, sink, &row, &error).await;
            return false;
        }
    };
    let resolved: Resolved = match server.resolved() {
        Some(resolved) => resolved,
        None => {
            if row.round_id.is_some()
                && let Err(error) =
                    crate::task::contract::charge_checkpoint(server, &row, usage).await
            {
                crate::task::contract::stop_recovery(
                    server,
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
        crate::task::contract::stop_recovery(server, sink, &row, reason).await;
        return false;
    }
    let task = match owner {
        Some(run) => match server.tasks.get(&run.task_id).await {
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
        Some(task) => match jeeves_state::dispatch::TaskDispatch::new(server.pool.clone())
            .get(&task.id)
            .await
        {
            Ok(Some(_)) => Some(server.session_write_lock("background-task-worker")),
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
    let (interrupt, steering) = match server.reserve_durable_turn(&turn_id, &session_id).await {
        Ok(pair) => pair,
        Err(reason) => {
            eprintln!("(jeeves) checkpoint {turn_id} remains open: {reason}");
            return false;
        }
    };
    let _guard = TurnGuard {
        server,
        turn_id: turn_id.clone(),
        session_id: session_id.clone(),
    };

    let control = task
        .as_ref()
        .map(|task| server.session_write_lock(&format!("task-control:{}", task.id)));
    let control_guard = match control.as_ref() {
        Some(lock) => Some(lock.lock().await),
        None => None,
    };
    if let Some(task) = &task {
        let expected = waiting
            .as_ref()
            .map(crate::wake::Wake::checkpoint_status)
            .unwrap_or("open");
        if !ownership::can_resume(server, sink, &row, task, expected).await {
            return false;
        }
    }
    let restored = crate::run_route::restore(server, &row, &resolved).await;
    let resolved = match restored {
        Ok(model) => model,
        Err(error) => {
            crate::task::contract::stop_recovery(server, sink, &row, &error.to_string()).await;
            return false;
        }
    };
    let acceptance = if let Some(task) = &task {
        let admission = match crate::task::contract::charge_checkpoint(server, &row, usage).await {
            Ok(()) => match server.tasks.get(&task.id).await {
                Ok(Some(current)) => crate::task::contract::admit(server, sink, &current)
                    .await
                    .map_err(|error| error.message),
                _ => Err("Recovered task is unavailable".into()),
            },
            Err(error) => Err(format!("Checkpoint usage could not be charged: {error}")),
        };
        match admission {
            Ok(acceptance) => acceptance,
            Err(reason) => {
                crate::task::contract::stop_recovery(server, sink, &row, &reason).await;
                return false;
            }
        }
    } else {
        Vec::new()
    };
    let worktree = crate::task::worktree::owned(&server.settings().home, task.as_ref());
    let preparation = match row.start_input_json.as_deref() {
        Some(encoded) => match crate::turn::initial::restore(
            server,
            &row,
            encoded,
            &messages,
            worktree.as_deref(),
        )
        .await
        {
            Ok(input) => Some(input),
            Err(reason) => {
                crate::task::contract::stop_recovery(server, sink, &row, &reason.to_string()).await;
                return false;
            }
        },
        None => None,
    };
    if let Some(wait) = &waiting {
        match wait.claim(server, &row.messages_json).await {
            Ok(true) => eprintln!(
                "(jeeves) task {} input dependencies settled; resuming authorized work",
                wait.task_id()
            ),
            Ok(false) => return false,
            Err(error) => {
                eprintln!("(jeeves) durable wait could not be claimed: {error}");
                return false;
            }
        }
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
        Some(id) => match server.runs.round_account(id, &round_id).await {
            Ok(account) => {
                usage.input_tokens = usage.input_tokens.max(account.tokens_in);
                usage.output_tokens = usage.output_tokens.max(account.tokens_out);
                account.wall_ms
            }
            Err(e) => {
                crate::task::contract::stop_recovery(
                    server,
                    sink,
                    &row,
                    &format!("Cannot read recovered round accounting: {e}"),
                )
                .await;
                return false;
            }
        },
        None => 0,
    };
    let plan = match &task {
        Some(task) => match crate::turn::plan::restore(&server.steps, &task.id).await {
            Ok(plan) => plan,
            Err(error) => {
                crate::task::contract::stop_recovery(
                    server,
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
    if let (Some(task), Some(run)) = (&task, &run_id) {
        if let Err(error) =
            jeeves_state::admission::resume(&server.pool, &task.id, run, &turn_id, &session_id)
                .await
        {
            crate::task::contract::stop_recovery(
                server,
                sink,
                &row,
                &format!("Recovered task activation failed: {error}"),
            )
            .await;
            return false;
        }
        if let Ok(Some(row)) = server.tasks.get(&task.id).await {
            crate::task::notify(sink, &row, Some("turn resumed"));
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
            tool_limits: Arc::new(jeeves_tools::web::TurnLimits::from_env()),
            resume: None,
            steering: Some(steering),
            checkpoint: Some(crate::turn::checkpoint_outlet(
                server,
                sink,
                &turn_id,
                &session_id,
                &row.user_message,
                run_id.as_deref(),
                1,
            )),
        };
        let execution = crate::turn::initial::InitialExecution {
            assignment: &row.user_message,
            input,
            task,
            acceptance,
            run_id,
            frame,
            started: std::time::Instant::now(),
            recovered: true,
        };
        return match Box::pin(execution.execute(server, resolved)).await {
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
    if let Err(error) = crate::interaction::receipt::started(
        server,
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
        tool_limits: Arc::new(jeeves_tools::web::TurnLimits::from_env()),
        resume: Some(jeeves_loop::Resume {
            operation_step: row.operation_step,
            round_id: round_id.clone(),
            messages,
            completed_iterations: row.iterations,
            usage,
        }),
        checkpoint: Some(crate::turn::checkpoint_outlet(
            server,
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
        server,
        &resolved,
        &row.user_message,
        Vec::new(),
        frame.clone(),
        None,
    )
    .await
    {
        Ok(full) => {
            let driven = crate::turn::driver::drive_task(
                crate::turn::driver::DriveTask {
                    server,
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
                server,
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
            if let Err(e) = outcome {
                eprintln!(
                    "(jeeves) the wrap-up of the resumed turn failed: {}",
                    e.message
                );
            }
        }
        Err(e) => {
            crate::turn::fail_turn(
                server,
                sink,
                &turn_id,
                run_id.as_deref(),
                task.as_ref().map(|task| task.id.as_str()),
                &e.message,
            )
            .await;
            eprintln!("(jeeves) resumed turn failed: {}", e.message);
        }
    }
    true
}
