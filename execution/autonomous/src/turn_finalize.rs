//! The shared tail of every turn: settlement, receipt, trace, notifications and memory.
use crate::turn_entry::TurnOutcome;
use crate::turn_execution::TurnExecutionHost;
use chrono::Local;
use jeeves_protocol::{
    ConsolidationCompletedNotification, ErrorObject, ServerNotification, TokenUsage,
    ToolCallRecord, ToolStatus, TurnCompletedNotification, TurnMeta, codes,
};
use jeeves_runtime::events::EventOutlet;
use jeeves_runtime::{
    ledger_writer,
    settlement::Settlement,
    task_host::narrow,
    turn_history::{fold_tool_activity, strip_echoed_footer},
    turn_settlement::settle_task,
    turn_state::FinishedTurn,
    turn_title,
};

pub async fn finalize_turn<H: TurnExecutionHost>(
    host: &H,
    sink: &dyn EventOutlet,
    mut turn: FinishedTurn<'_>,
) -> Result<TurnOutcome, ErrorObject> {
    let settings = host.settings();
    turn.result.reply = strip_echoed_footer(&turn.result.reply).to_string();
    let Settlement {
        suspended_reason,
        carried_task,
        waiting_for_jobs,
        input_wait_committed,
        ..
    } = settle_task(host, sink, &mut turn).await?;
    let FinishedTurn {
        session_id,
        turn_id,
        user_message,
        resolved,
        result,
        route_reason,
        retries,
        goal_status,
        goal_rounds,
        history,
        recovered,
        started,
        run_id,
        decision: _,
    } = turn;

    host.completion_flush().await;

    let spill_dir = settings.home.join("spill");
    let mut reply = fold_tool_activity(&result.reply, &result.tool_calls, Some(&spill_dir));
    if result.stop_reason == jeeves_model::StopReason::MaxTokens && !result.interrupted {
        reply.push_str("\n\n(The output limit was reached; this response is incomplete.)");
    }
    if waiting_for_jobs {
        reply.push_str("\n\n(Background jobs are still running; task completion is pending.)");
    }
    if input_wait_committed {
        reply.push_str("\n\n(Waiting for the declared input; task completion is pending.)");
    }

    let meta = TurnMeta {
        iterations: result.iterations,
        latency_ms: started.elapsed().as_millis() as i32,
        tools: result
            .tool_calls
            .iter()
            .map(|call| ToolCallRecord {
                tool: call.name.clone(),
                status: if call.ok() {
                    ToolStatus::Ok
                } else {
                    ToolStatus::Error
                },
                duration_ms: Some(narrow(call.duration_ms)),
            })
            .collect(),
        model: Some(resolved.model.clone()),
        provider: Some(resolved.provider_id.clone()),
        usage: Some(TokenUsage {
            input_tokens: narrow(result.usage.input_tokens),
            output_tokens: narrow(result.usage.output_tokens),
        }),
        interrupted: result.interrupted,
        guard_hits: result.guard.hits,
        guard_note: result.guard.note.clone(),
        retries,
        goal_status: goal_status.clone(),
        goal_rounds,
        route_reason: route_reason.clone(),
        started_tasks: host.started_tasks(&session_id, &turn_id).await?,
    };

    let meta_json = serde_json::to_string(&meta).map_err(crate::turn_execution::internal)?;

    host.trace(serde_json::json!({
        "ts": Local::now().to_rfc3339(),
        "turnId": turn_id,
        "sessionId": session_id,
        "userMessage": user_message,
        "reply": reply,
        "meta": meta,
        "tools": result
            .tool_calls
            .iter()
            .enumerate()
            .map(|(index, call)| serde_json::json!({
                "tool": call.name,
                "callIndex": index,
                "durationMs": call.duration_ms,
                "status": if call.ok() { "ok" } else { "error" },
            }))
            .collect::<Vec<_>>(),
        "retries": retries,
        "tokens": {
            "input": result.usage.input_tokens,
            "output": result.usage.output_tokens,
            "estimatedInput": result.estimated_input_tokens,
            "observedInput": result.observed_input_tokens,
            "turnBudget": settings.turn_token_budget,
        },
        "history": {
            "turnsTotal": history.turns_total,
            "turnsKept": history.turns_kept,
            "compacted": history.compacted,
        },
        "steps": result.iterations,
        "stopDetail": result.stop_detail,
    }));

    let session_write_lock =
        jeeves_runtime::task_host::TaskHost::session_write_lock(host, &session_id);
    let write_guard = session_write_lock.lock().await;

    let mut steers = host
        .steering_of(&turn_id)
        .map(|steering| {
            steering
                .lock()
                .expect("the steering lock cannot be poisoned")
                .all()
        })
        .unwrap_or_default();
    if let Some(run) = &run_id {
        steers.extend(
            jeeves_runtime::revisions::list(host.pool(), run)
                .await
                .map_err(crate::turn_execution::internal)?,
        );
    }
    let browser_task = if let Some(task) = &carried_task {
        jeeves_state::browser::exists_for_task(host.pool(), &task.id)
            .await
            .unwrap_or(true)
    } else {
        false
    };
    let completed = ServerNotification::TurnCompleted(Box::new(TurnCompletedNotification {
        turn_id: turn_id.clone(),
        reply: result.reply.clone(),
        iterations: result.iterations,
        usage: Some(TokenUsage {
            input_tokens: narrow(result.usage.input_tokens),
            output_tokens: narrow(result.usage.output_tokens),
        }),
        meta,
    }));
    jeeves_state::interactions::record_exchange(
        host.pool(),
        jeeves_state::chat::Exchange {
            user: user_message,
            steers: &steers,
            assistant: &reply,
            session_id: &session_id,
            source: if browser_task {
                "browser-task"
            } else {
                "app-server"
            },
            meta: Some(&meta_json),
            task_id: carried_task.as_ref().map(|task| task.id.as_str()),
        },
        jeeves_state::interactions::Completion {
            turn: &turn_id,
            close_checkpoint: carried_task.is_none() && suspended_reason.is_none(),
            result: &serde_json::json!({"turnId":turn_id}).to_string(),
            event: &serde_json::to_string(&completed).map_err(crate::turn_execution::internal)?,
            origin: if recovered {
                jeeves_state::interactions::Origin::Resumed
            } else {
                jeeves_state::interactions::Origin::Turn
            },
        },
    )
    .await
    .map_err(|error| ErrorObject {
        code: codes::INTERNAL_ERROR,
        message: format!("Could not commit the conversation and receipt: {error}"),
        data: None,
    })?;

    let ledger_sink =
        ledger_writer::LedgerSink::new(&settings.home, settings.ledger_inline_max.max(0) as usize);
    let ledger_entries = ledger_writer::entries_for_turn(
        &ledger_sink,
        &session_id,
        &turn_id,
        user_message,
        &result.messages,
        &reply,
    );
    if let Err(error) = host
        .ledger()
        .append(&session_id, &turn_id, &ledger_entries, user_message)
        .await
    {
        eprintln!(
            "(jeeves) ledger write failed (the conversation is stored; this turn is unaffected): {error}"
        );
    }

    if let Err(error) = host
        .chat()
        .observe_context(
            &session_id,
            result.observed_input_tokens as i64,
            result.estimated_input_tokens as i64,
        )
        .await
    {
        eprintln!("(jeeves) observed context size not recorded (this turn is unaffected): {error}");
    }

    if waiting_for_jobs
        && let Some(task) = &carried_task
        && let Ok(Some(wait)) = jeeves_state::waits::JobWaits::new(host.pool().clone())
            .get(&task.id)
            .await
        && wait.state == "waiting"
    {
        host.arm_wait(sink, jeeves_runtime::waits::Wake::Jobs(wait));
    }

    if input_wait_committed
        && let Some(task) = &carried_task
        && let Ok(Some(wait)) =
            jeeves_state::external_waits::ExternalWaits::new(host.pool().clone())
                .waiting(&task.id)
                .await
        && wait.state == "waiting"
    {
        host.arm_wait(sink, jeeves_runtime::waits::Wake::Input(wait));
    }

    if !host.memory_worker_exists() && settings.learns_automatically() {
        let resolved = jeeves_model::meter::metered(
            host.pool(),
            resolved,
            "workspace-memory",
            &jeeves_runtime::turn_lifecycle::new_turn_id(),
            None,
            "memory",
        );
        let new_facts = jeeves_memory::consolidation::consolidate_if_due(
            host.chat(),
            host.facts(),
            host.episodes(),
            resolved.client.as_ref(),
            &resolved.small_model,
            settings.consolidate_every,
        )
        .await
        .unwrap_or(0);
        if new_facts > 0 {
            sink.notification(ServerNotification::ConsolidationCompleted(
                ConsolidationCompletedNotification {
                    new_facts: new_facts as i32,
                },
            ));
        }
    } else if host.memory_worker_exists() {
        host.memory_worker_wake();
        if turn_title::wants_title(&session_id) {
            let titler = jeeves_model::meter::metered(
                host.pool(),
                resolved,
                &session_id,
                &turn_id,
                run_id.as_deref(),
                "title",
            );
            let chat = host.chat().clone();
            let session_id = session_id.clone();
            tokio::spawn(
                async move { turn_title::name_session(&chat, &titler, &session_id).await },
            );
        }
        let resolved = jeeves_model::meter::metered(
            host.pool(),
            resolved,
            &session_id,
            &turn_id,
            run_id.as_deref(),
            "summary",
        );
        let host = host.clone_host();
        let session_id = session_id.clone();
        tokio::spawn(async move {
            jeeves_runtime::turn_history::precompact(host.as_ref(), &resolved, &session_id).await
        });
    }
    drop(write_guard);

    sink.notification(completed);
    Ok(TurnOutcome { turn_id })
}
