use jeeves_protocol::{
    ConsolidationCompletedNotification, ErrorObject, JSONRPC_VERSION, JsonRpcMessage,
    JsonRpcResponse, RequestId, ServerNotification, TurnStartParams, TurnStartResponse, codes,
};
use jeeves_provider::Resolved;
use std::sync::Arc;

use super::{TurnFrame, TurnGuard, checkpoint_outlet, new_turn_id, resolve_turn_cwd, session_cwd};
use crate::{EventSink, Server, route};

pub(crate) struct ConversationTurn<'a> {
    pub message_id: &'a str,
    pub channel: bool,
    pub use_inline_task: bool,
}

pub(crate) enum Origin<'a> {
    Direct,
    Conversation(ConversationTurn<'a>, Option<&'a jeeves_tools::Tool>),
    Task(&'a jeeves_state::dispatch::DispatchRow, &'a str),
    Clock(&'a str),
}

pub(crate) struct TurnOutcome {
    pub turn_id: String,
    pub reply: String,
    pub review: Option<String>,
}

pub async fn run_turn(
    server: &Server,
    params: TurnStartParams,
    id: RequestId,
    sink: &EventSink,
) -> Result<(), ErrorObject> {
    run_turn_inner(server, params, id, sink, Origin::Direct).await
}

pub(crate) async fn run_turn_inner(
    server: &Server,
    params: TurnStartParams,
    id: RequestId,
    sink: &EventSink,
    origin: Origin<'_>,
) -> Result<(), ErrorObject> {
    let outcome = execute_turn(server, params, sink, origin).await?;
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

pub(crate) async fn execute_turn(
    server: &Server,
    params: TurnStartParams,
    sink: &EventSink,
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
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "default".into());

    if let Some(worker) = server.memory_worker.as_ref() {
        let pending = worker.take_pending();
        if pending > 0 {
            sink.notification(ServerNotification::ConsolidationCompleted(
                ConsolidationCompletedNotification { new_facts: pending },
            ));
        }
    }

    let mut task = match &origin {
        Origin::Task(row, _) => server.tasks.get(&row.task_id).await,
        Origin::Clock(_) => Ok(None),
        Origin::Conversation(turn, _) if !turn.use_inline_task => Ok(None),
        _ => server.tasks.active(&session_id).await,
    }
    .map_err(|e| ErrorObject {
        code: codes::INTERNAL_ERROR,
        message: format!("Cannot read task state: {e}"),
        data: None,
    })?;
    if dispatch.is_some() && task.is_none() {
        return Err(ErrorObject {
            code: codes::INVALID_PARAMS,
            message: "Dispatched task no longer exists".into(),
            data: None,
        });
    }
    let resolved: Resolved = server.resolved().ok_or_else(|| ErrorObject {
        code: codes::PROVIDER_ERROR,
message: "The model is not configured yet: no API key. Open Settings → Models and add one (the key goes to the system keychain), or in a terminal: /model add <name> <provider> --env VAR."
            .to_string(),
        data: None,
    })?;

    let turn_id = match &origin {
        Origin::Task(row, _) => row.turn_id.clone(),
        Origin::Clock(key) => (*key).to_owned(),
        Origin::Conversation(turn, _) => {
            jeeves_protocol::interaction_turn_id(turn.message_id, turn.channel)
        }
        Origin::Direct => new_turn_id(),
    };
    if let Err(why) = server.home_capacity().await {
        eprintln!("(jeeves) turn refused: {why}");
        return Err(ErrorObject {
            code: codes::INTERNAL_ERROR,
            message: why,
            data: None,
        });
    }
    let (interrupt, steering) = (if dispatch.is_some() {
        server.reserve_durable_turn(&turn_id, &session_id).await
    } else {
        server.begin_turn(&turn_id, &session_id)
    })
    .map_err(|reason| {
        let message = match reason {
            jeeves_engine::AdmissionError::AtCapacity { .. } => {
                format!("{reason}; try again when one finishes (JEEVES_MAX_TURNS)")
            }
            jeeves_engine::AdmissionError::SessionBusy(_) => {
                format!("{reason}; wait for it or use turn/steer")
            }
            jeeves_engine::AdmissionError::DuplicateTurn(_) => reason.to_string(),
        };
        eprintln!("(jeeves) turn refused: {message}");
        ErrorObject {
            code: codes::SESSION_BUSY,
            message,
            data: None,
        }
    })?;
    let _guard = TurnGuard {
        server,
        turn_id: turn_id.clone(),
        session_id: session_id.clone(),
    };

    let task_lock = task
        .as_ref()
        .map(|task| server.session_write_lock(&format!("task-control:{}", task.id)));
    let task_guard = match &task_lock {
        Some(lock) => Some(lock.lock().await),
        None => None,
    };
    if let Some(selected) = &task {
        crate::task::integration::require_integrated(server, &selected.id).await?;
        let current = server
            .tasks
            .get(&selected.id)
            .await
            .map_err(|e| ErrorObject {
                code: codes::INTERNAL_ERROR,
                message: format!("Cannot recheck task admission: {e}"),
                data: None,
            })?;
        let dispatched = jeeves_state::dispatch::TaskDispatch::new(server.pool.clone())
            .get(&selected.id)
            .await
            .map_err(|e| ErrorObject {
                code: codes::INTERNAL_ERROR,
                message: format!("Cannot read task dispatch: {e}"),
                data: None,
            })?;
        if !current.as_ref().is_some_and(|t| t.status.is_open())
            || (dispatch.is_none() && dispatched.is_some())
            || (dispatch.is_some()
                && !current
                    .as_ref()
                    .is_some_and(|t| t.status == jeeves_state::TaskStatus::Pending))
        {
            return Err(ErrorObject {
                code: codes::SESSION_BUSY,
                message: "Task admission changed; inspect its current state before continuing"
                    .into(),
                data: None,
            });
        }
        task = current;
    }

    if let Some(task) = &task
        && let Some(checkpoint) = crate::task::recovery::checkpoint(server, task).await?
    {
        crate::task::recovery::require_known(&checkpoint)?;
    }

    let task_root = resolve_turn_cwd(&task.as_ref().and_then(|row| row.cwd.clone()))?;
    let worktree = crate::task::worktree::owned(&server.settings().home, task.as_ref());
    let requested = resolve_turn_cwd(&params.cwd)?;
    if let Some(root) = &worktree {
        jeeves_tools::roots::check_worktree(root, requested.as_deref().unwrap_or(root)).map_err(
            |message| ErrorObject {
                code: codes::INVALID_PARAMS,
                message,
                data: None,
            },
        )?;
    }
    let tier = route::clean_tier(params.tier.as_deref())?
        .or_else(|| task.as_ref().and_then(|task| task.tier.clone()));

    let acceptance = match &task {
        Some(task) => crate::task::contract::admit(server, sink, task).await?,
        None => Vec::new(),
    };
    let mut turn_cwd = requested.or(task_root);
    if !channel && turn_cwd.is_none() {
        turn_cwd = session_cwd(server, &session_id).await;
    }

    let mut input = super::initial::StartInput::new(turn_cwd.as_deref(), tier, params.attachments);

    let run_id = if let Some(task) = &task {
        input.pin_attachments(server).await?;
        let target = server
            .notifier
            .as_ref()
            .and_then(|notifier| notifier.delivery_target());
        jeeves_state::admission::TaskRunAdmission {
            task_id: &task.id,
            session_id: &session_id,
            turn_id: &turn_id,
            run_id: &turn_id,
            assignment: &params.message,
            start_input_json: &serde_json::to_string(&input).map_err(crate::rpc_error::internal)?,
            expected_status: task.status,
            lease_owner: dispatch.as_ref().map(|(_, owner)| *owner),
            notify_requested: server.notifier.is_some(),
            notify_target: target.as_deref(),
        }
        .commit(&server.pool)
        .await
        .map_err(crate::rpc_error::internal)?;
        if let Ok(Some(row)) = server.tasks.get(&task.id).await {
            crate::task::notify(sink, &row, None);
        }
        Some(turn_id.clone())
    } else {
        None
    };
    drop(task_guard);

    let checkpoint = checkpoint_outlet(
        server,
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
        tool_limits: Arc::new(jeeves_tools::web::TurnLimits::from_env()),
        steering: (!channel).then_some(steering),
        resume: None,
        checkpoint: Some(checkpoint),
    };
    let execution = super::initial::InitialExecution {
        assignment: &params.message,
        input,
        recovered: false,
        task,
        acceptance,
        run_id,
        frame,
        started,
    };
    Box::pin(execution.execute(server, resolved)).await
}
