//! Workbench turn entry: explicit identities, admission and shared execution.
use crate::turn_execution::TurnExecutionHost;
use crate::turn_initial::{InitialExecution, StartInput};
use crate::turn_lifecycle::{TurnGuard, checkpoint_outlet};
use jeeves_model::Resolved;
use jeeves_protocol::{
    ConsolidationCompletedNotification, ErrorObject, JSONRPC_VERSION, JsonRpcMessage,
    JsonRpcResponse, RequestId, ServerNotification, TurnStartParams, TurnStartResponse, codes,
};
use jeeves_runtime::events::EventOutlet;
use jeeves_runtime::{
    turn_context::{TurnFrame, resolve_turn_cwd, session_cwd},
    turn_lifecycle::new_turn_id,
};
use std::sync::Arc;

pub struct ConversationTurn<'a> {
    pub message_id: &'a str,
    pub channel: bool,
    pub use_inline_task: bool,
}

pub enum Origin<'a> {
    Direct,
    Conversation(ConversationTurn<'a>, Option<&'a jeeves_tools::Tool>),
    Task(&'a jeeves_state::dispatch::DispatchRow, &'a str),
}

pub struct TurnOutcome {
    pub turn_id: String,
}

pub async fn run_turn<H: TurnExecutionHost>(
    host: &H,
    params: TurnStartParams,
    id: RequestId,
    sink: &dyn EventOutlet,
) -> Result<(), ErrorObject> {
    let outcome = execute_turn(host, params, sink, Origin::Direct).await?;
    sink.response(JsonRpcMessage::Response(JsonRpcResponse {
        jsonrpc: JSONRPC_VERSION.to_string(),
        id,
        result: serde_json::to_value(TurnStartResponse {
            turn_id: outcome.turn_id,
        })
        .expect("serialises"),
    }));
    Ok(())
}

pub async fn execute_turn<H: TurnExecutionHost>(
    host: &H,
    params: TurnStartParams,
    sink: &dyn EventOutlet,
    origin: Origin<'_>,
) -> Result<TurnOutcome, ErrorObject> {
    let started = std::time::Instant::now();
    let dispatch = match &origin {
        Origin::Task(row, owner) => Some((*row, *owner)),
        _ => None,
    };
    let channel = matches!(&origin, Origin::Conversation(turn, _) if turn.channel);
    let session_id = params
        .session_id
        .clone()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "default".into());

    let pending = host.memory_worker_take_pending();
    if pending > 0 {
        sink.notification(ServerNotification::ConsolidationCompleted(
            ConsolidationCompletedNotification {
                new_facts: pending as i32,
            },
        ));
    }

    let mut task = match &origin {
        Origin::Task(row, _) => host.tasks().get(&row.task_id).await,
        Origin::Conversation(turn, _) if !turn.use_inline_task => Ok(None),
        _ => host.tasks().active(&session_id).await,
    }
    .map_err(|error| ErrorObject {
        code: codes::INTERNAL_ERROR,
        message: format!("Cannot read task state: {error}"),
        data: None,
    })?;
    if dispatch.is_some() && task.is_none() {
        return Err(ErrorObject {
            code: codes::INVALID_PARAMS,
            message: "Dispatched task no longer exists".into(),
            data: None,
        });
    }
    let resolved: Resolved = host.resolved().ok_or_else(|| ErrorObject {
        code: codes::PROVIDER_ERROR,
        message: "The model is not configured yet: no API key. Open Settings → Models and add one (the key goes to the system keychain), or in a terminal: /model add <name> <provider> --env VAR."
            .to_string(),
        data: None,
    })?;

    let turn_id = match &origin {
        Origin::Task(row, _) => row.turn_id.clone(),
        Origin::Conversation(turn, _) => {
            jeeves_protocol::interaction_turn_id(turn.message_id, turn.channel)
        }
        Origin::Direct => new_turn_id(),
    };
    if let Err(reason) = host.home_capacity().await {
        eprintln!("(jeeves) turn refused: {reason}");
        return Err(ErrorObject {
            code: codes::INTERNAL_ERROR,
            message: reason,
            data: None,
        });
    }
    let (interrupt, steering) = (if dispatch.is_some() {
        host.reserve_durable_turn(&turn_id, &session_id).await
    } else {
        host.begin_turn(&turn_id, &session_id)
    })
    .map_err(|reason| {
        let message = match reason {
            jeeves_kernel::AdmissionError::AtCapacity { .. } => {
                format!("{reason}; try again when one finishes (JEEVES_MAX_TURNS)")
            }
            jeeves_kernel::AdmissionError::SessionBusy(_) => {
                format!("{reason}; wait for it or use turn/steer")
            }
            jeeves_kernel::AdmissionError::DuplicateTurn(_)
            | jeeves_kernel::AdmissionError::Draining => reason.to_string(),
        };
        eprintln!("(jeeves) turn refused: {message}");
        ErrorObject {
            code: codes::SESSION_BUSY,
            message,
            data: None,
        }
    })?;
    let _guard = TurnGuard {
        host,
        turn_id: turn_id.clone(),
        session_id: session_id.clone(),
    };

    let task_lock = task.as_ref().map(|task| {
        jeeves_runtime::task_host::TaskHost::session_write_lock(
            host,
            &format!("task-control:{}", task.id),
        )
    });
    let task_guard = match &task_lock {
        Some(lock) => Some(lock.lock().await),
        None => None,
    };
    if let Some(selected) = &task {
        jeeves_runtime::task_integration::require_integrated(host, &selected.id).await?;
        task = Some(
            jeeves_runtime::lifecycle::admission_candidate(
                host.pool(),
                &selected.id,
                dispatch.is_some(),
            )
            .await
            .map_err(|error| ErrorObject {
                code: codes::SESSION_BUSY,
                message: error.to_string(),
                data: None,
            })?,
        );
    }

    let task_root = resolve_turn_cwd(&task.as_ref().and_then(|row| row.cwd.clone()))?;
    let worktree = jeeves_runtime::task_worktree::owned(&host.home(), task.as_ref());
    let requested = resolve_turn_cwd(&params.cwd)?;
    let local_sources = if let Some(scope) = params.local_source_scope {
        let invalid = |message: String| ErrorObject {
            code: codes::INVALID_PARAMS,
            message,
            data: None,
        };
        if !matches!(&origin, Origin::Conversation(_, _))
            || channel
            || task.is_some()
            || params.attachments.is_some()
        {
            return Err(invalid(
                "Local source scope requires an owner turn without a task or attachments".into(),
            ));
        }
        let cwd = requested
            .clone()
            .ok_or_else(|| invalid("Local source scope requires cwd".into()))?;
        Some(
            tokio::task::spawn_blocking(move || {
                jeeves_tools::source_scope::LocalSources::bind(&cwd, &scope)
            })
            .await
            .map_err(crate::turn_execution::internal)?
            .map_err(|error| invalid(format!("Invalid local source scope: {error}")))?,
        )
    } else {
        None
    };
    if let Some(root) = &worktree {
        jeeves_tools::roots::check_worktree(root, requested.as_deref().unwrap_or(root)).map_err(
            |message| ErrorObject {
                code: codes::INVALID_PARAMS,
                message,
                data: None,
            },
        )?;
    }
    let tier = host
        .clean_tier(params.tier.as_deref())?
        .or_else(|| task.as_ref().and_then(|task| task.tier.clone()));

    let acceptance = match &task {
        Some(task) => jeeves_runtime::contract::admit(host, sink, task).await?,
        None => Vec::new(),
    };
    let mut turn_cwd = requested.or(task_root);
    if !channel && turn_cwd.is_none() {
        turn_cwd = session_cwd(host, &session_id).await;
    }

    let mut input = StartInput::new(turn_cwd.as_deref(), tier, params.attachments);

    let run_id = if let Some(task) = &task {
        input.pin_attachments(&host.home()).await?;
        jeeves_runtime::lifecycle::admit(
            host.pool(),
            jeeves_state::admission::TaskRunAdmission {
                task_id: &task.id,
                session_id: &session_id,
                turn_id: &turn_id,
                run_id: &turn_id,
                expected_status: task.status,
                lease_owner: dispatch.as_ref().map(|(_, owner)| *owner),
                notify_requested: host.notifier().is_some(),
                notify_target: host.delivery_target().as_deref(),
            },
            &params.message,
            &serde_json::to_string(&input).map_err(crate::turn_execution::internal)?,
        )
        .await
        .map_err(crate::turn_execution::internal)?;
        if let Ok(Some(row)) = host.tasks().get(&task.id).await {
            jeeves_runtime::task_host::notify(sink, &row, None);
        }
        Some(turn_id.clone())
    } else {
        None
    };
    drop(task_guard);

    let checkpoint = checkpoint_outlet(
        host,
        sink,
        &turn_id,
        &session_id,
        &params.message,
        run_id.as_deref(),
        1,
    );
    let frame = TurnFrame {
        interaction_tool: match origin {
            Origin::Conversation(_, tool) => tool,
            _ => None,
        },
        session_id: &session_id,
        turn_id: &turn_id,
        sink,
        interrupt: Some(interrupt),
        worktree,
        turn_cwd,
        local_sources,
        tool_limits: Arc::new(jeeves_tools::web::TurnLimits::with_sources(
            host.settings().search_max_per_turn,
            host.settings().search_bing,
            host.settings().search_ddg,
            host.settings().public_dns,
        )),
        steering: (!channel).then_some(steering),
        resume: None,
        checkpoint: Some(checkpoint),
    };
    let execution = InitialExecution::new(
        &params.message,
        input,
        task,
        acceptance,
        run_id,
        frame,
        false,
        started,
    );
    Box::pin(execution.execute(host, resolved)).await
}
