//! Test-only RPC surface for assistant workbench integration tests.
//!
//! Production routes live in `jeeves-app-server::rpc`; this helper calls the same product
//! functions for tests that stay inside the assistant crate.
use super::{EventSink, Server, narrow};
use jeeves_protocol::{
    ErrorObject, JSONRPC_VERSION, JsonRpcError, JsonRpcMessage, JsonRpcRequest, JsonRpcResponse,
    ModelInfo, ModelListParams, ModelListResponse, RequestId, SessionGetParams, SessionGetResponse,
    SessionSummary, SessionViewParams, TaskActionParams, TaskCreateParams, TaskEventsParams,
    TaskGetParams, TaskListParams, TurnStartParams, codes, methods,
};
use jeeves_runtime::events::EventOutlet;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

enum Outcome {
    Value(Value),
    SelfSent,
}

pub async fn handle(server: &Server, request: JsonRpcRequest, sink: EventSink) {
    let id = request.id.clone();
    let message = match route(server, &request.method, request.params.as_ref(), &id, &sink).await {
        Ok(Outcome::Value(value)) => JsonRpcMessage::Response(JsonRpcResponse {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id,
            result: value,
        }),
        Ok(Outcome::SelfSent) => return,
        Err(error) => JsonRpcMessage::Error(JsonRpcError {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: Some(id),
            error,
        }),
    };
    sink.response(message);
}

fn parse<T: DeserializeOwned>(params: Option<&Value>, method: &str) -> Result<T, ErrorObject> {
    let value = params.cloned().unwrap_or_else(|| serde_json::json!({}));
    serde_json::from_value(value).map_err(|e| ErrorObject {
        code: codes::INVALID_PARAMS,
        message: format!("{method} got bad parameters: {e}"),
        data: None,
    })
}

fn respond<T: Serialize>(value: T) -> Result<Outcome, ErrorObject> {
    Ok(Outcome::Value(
        serde_json::to_value(value).map_err(crate::error::internal)?,
    ))
}

fn iso(at: String) -> String {
    chrono::NaiveDateTime::parse_from_str(&at, "%Y-%m-%d %H:%M:%S")
        .map(|naive| {
            naive
                .and_utc()
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
        })
        .unwrap_or(at)
}

fn session(row: jeeves_state::SessionRow) -> SessionSummary {
    SessionSummary {
        id: row.id,
        title: row.title,
        messages: narrow(row.messages),
        started_at: row.started_at.map(iso),
        last_at: row.last_at.map(iso),
        cwd: row.cwd,
    }
}

fn no_such_session(id: &str) -> ErrorObject {
    ErrorObject {
        code: codes::INVALID_PARAMS,
        message: format!("No such session: {id}. Call session/main for the main conversation ID."),
        data: None,
    }
}

async fn route(
    server: &Server,
    method: &str,
    params: Option<&Value>,
    request_id: &RequestId,
    sink: &dyn EventOutlet,
) -> Result<Outcome, ErrorObject> {
    match method {
        methods::MODEL_LIST => {
            let p: ModelListParams = parse(params, method)?;
            let data = server
                .host
                .catalog
                .entries()
                .iter()
                .filter(|info| p.provider.as_deref().is_none_or(|want| info.id == want))
                .map(|info| ModelInfo {
                    id: info.model.clone(),
                    provider: info.id.clone(),
                    label: None,
                    flagship: Some(info.model.clone()),
                    fast: info.small_model.clone(),
                })
                .collect();
            respond(ModelListResponse {
                data,
                next_cursor: None,
            })
        }
        methods::CONFIG_WRITE => {
            let p: jeeves_protocol::ConfigWriteParams = parse(params, method)?;
            let view = server
                .apply_config_patch(&p.patch)
                .map_err(|message| ErrorObject {
                    code: codes::INVALID_PARAMS,
                    message,
                    data: None,
                })?;
            respond(jeeves_protocol::ConfigWriteResponse { config: view })
        }
        methods::APPROVAL_PENDING => {
            let p: jeeves_protocol::ApprovalPendingParams = parse(params, method)?;
            respond(
                server
                    .host
                    .extension
                    .approvals_list(server, &p.session_id)
                    .await?,
            )
        }
        methods::APPROVAL_RESPOND => {
            let p: jeeves_protocol::ApprovalRespondParams = parse(params, method)?;
            respond(
                server
                    .host
                    .extension
                    .approvals_answer(server, sink, &p)
                    .await?,
            )
        }
        methods::APPROVAL_NOTICE => {
            respond(super::hosts::devices::notice(server, parse(params, method)?).await?)
        }
        methods::APPROVAL_NOTICE_DECISION => {
            respond(super::hosts::devices::decision(server, parse(params, method)?).await?)
        }
        methods::APPROVAL_PUSH_KEY => respond(server.sessions.push.public_key()?),
        methods::APPROVAL_PUSH_SUBSCRIBE => respond(
            server
                .sessions
                .push
                .subscribe(parse(params, method)?)
                .await?,
        ),
        methods::APPROVAL_LOG => respond(crate::models::approval_log(&server.engine).await),
        methods::DEVICE_PAIR => respond(
            super::hosts::devices::pair(&server.sessions.push, parse(params, method)?).await?,
        ),
        methods::EXECUTOR_CONTROL => respond(
            server
                .host
                .browser
                .executor_status()
                .await
                .map_err(crate::error::internal)?,
        ),
        methods::EXECUTOR_STOP => respond(
            server
                .host
                .browser
                .emergency_stop()
                .await
                .map_err(crate::error::internal)?,
        ),
        methods::EXECUTOR_RELEASE => {
            let p: jeeves_protocol::ExecutorReleaseParams = parse(params, method)?;
            respond(
                server
                    .host
                    .browser
                    .release(p.expected_generation)
                    .await
                    .map_err(crate::error::internal)?,
            )
        }
        methods::BROWSER_LIST => {
            let p: jeeves_protocol::BrowserListParams = parse(params, method)?;
            respond(
                server
                    .host
                    .browser
                    .list(&server.engine.chat, &p.session_id)
                    .await?,
            )
        }
        methods::BROWSER_START => {
            let p: jeeves_protocol::BrowserStartParams = parse(params, method)?;
            respond(server.host.browser.start(&server.engine.tasks, p).await?)
        }
        methods::BROWSER_INPUT => respond(
            server
                .host
                .browser
                .human_input(parse(params, method)?)
                .await
                .map_err(crate::error::internal)?,
        ),
        methods::DEVICE_REVOKE => respond(
            super::hosts::devices::revoke(&server.sessions.push, parse(params, method)?).await?,
        ),
        methods::DEVICE_LIST => respond(super::hosts::devices::list(&server.engine.pool).await?),
        methods::DEVICE_REPORT => respond(
            super::hosts::devices::report(&server.engine.pool, parse(params, method)?).await?,
        ),
        methods::DESKTOP_STATUS => respond(
            server
                .desktop_status(parse(params, method)?)
                .await
                .map_err(crate::error::internal)?,
        ),
        methods::DESKTOP_SELECT => respond(
            server
                .desktop_select(parse(params, method)?)
                .await
                .map_err(crate::error::internal)?,
        ),
        methods::DESKTOP_OBSERVE => respond(
            server
                .desktop_observe(parse(params, method)?)
                .await
                .map_err(crate::error::internal)?,
        ),
        methods::DESKTOP_ACT => respond(
            server
                .desktop_act(parse(params, method)?)
                .await
                .map_err(crate::error::internal)?,
        ),
        methods::DESKTOP_TAKEOVER => respond(
            server
                .desktop_takeover(parse(params, method)?)
                .await
                .map_err(crate::error::internal)?,
        ),
        methods::DESKTOP_MODEL => respond(
            server
                .desktop_model(parse(params, method)?)
                .await
                .map_err(crate::error::internal)?,
        ),
        methods::DESKTOP_FRAME => respond(
            server
                .desktop_frame(parse(params, method)?)
                .await
                .map_err(crate::error::internal)?,
        ),
        methods::DESKTOP_SHARE => respond(
            server
                .desktop_share(parse(params, method)?)
                .await
                .map_err(crate::error::internal)?,
        ),
        methods::SESSION_PERMISSION_GET => {
            let p: jeeves_protocol::SessionPermissionGetParams = parse(params, method)?;
            respond(server.permission_view(&p.session_id).await?)
        }
        methods::SESSION_PERMISSION_SET => {
            let p: jeeves_protocol::SessionPermissionSetParams = parse(params, method)?;
            respond(server.set_permission(p, sink).await?)
        }
        methods::SESSION_GET => {
            let p: SessionGetParams = parse(params, method)?;
            let row = server
                .engine
                .chat
                .session(&p.session_id)
                .await
                .map_err(crate::error::internal)?;
            match row {
                Some(row) => respond(SessionGetResponse {
                    session: session(row),
                }),
                None => Err(no_such_session(&p.session_id)),
            }
        }
        methods::SESSION_MAIN => respond(server.host.extension.main_session(server, sink).await?),
        methods::TURN_START => {
            let p: TurnStartParams = parse(params, method)?;
            server
                .host
                .extension
                .submit_main(server, p, request_id.clone(), sink)
                .await?;
            Ok(Outcome::SelfSent)
        }
        methods::TURN_INTERRUPT => {
            let p: jeeves_protocol::TurnInterruptParams = parse(params, method)?;
            let interrupted = server.interrupt_turn(&p.turn_id);
            respond(jeeves_protocol::TurnInterruptResponse { interrupted })
        }
        methods::TURN_OPERATIONS => {
            let p: jeeves_protocol::TurnOperationsParams = parse(params, method)?;
            respond(crate::turn::operations::inspect(server, &p).await?)
        }
        methods::TURN_RECONCILE => {
            let p: jeeves_protocol::TurnReconcileParams = parse(params, method)?;
            respond(crate::turn::operations::reconcile(server, p).await?)
        }
        methods::TASK_CREATE => {
            let mut p: TaskCreateParams = parse(params, method)?;
            let main = server
                .host
                .extension
                .require_main(p.session_id.as_deref())?;
            server.host.extension.main_session(server, sink).await?;
            p.session_id = Some(main.into());
            respond(crate::task::create(server, p).await?)
        }
        methods::TASK_START => respond(
            crate::task::start(
                server,
                sink,
                parse::<jeeves_protocol::TaskStartParams>(params, method)?,
            )
            .await?,
        ),
        methods::TASK_GET => {
            let p: TaskGetParams = parse(params, method)?;
            respond(crate::task::get(server, &p.task_id).await?)
        }
        methods::TASK_LIST => {
            let p = match params.filter(|v| !v.is_null()) {
                Some(value) => parse(Some(value), method)?,
                None => TaskListParams { cursor: None },
            };
            respond(crate::task::list(server, p.cursor.as_deref()).await?)
        }
        methods::TASK_VIEW => {
            let p: SessionViewParams = parse(params, method)?;
            respond(crate::task::view_of(server, &p.session_id).await?)
        }
        methods::TASK_EVENTS => {
            respond(crate::task::events(server, parse::<TaskEventsParams>(params, method)?).await?)
        }
        methods::TASK_WAIT => respond(
            crate::task::inputs::declare(
                server,
                sink,
                parse::<jeeves_protocol::TaskWaitParams>(params, method)?,
            )
            .await?,
        ),
        methods::TASK_SIGNAL => respond(
            crate::task::inputs::signal(
                server,
                parse::<jeeves_protocol::TaskSignalParams>(params, method)?,
            )
            .await?,
        ),
        methods::TASK_WAKE => respond(
            crate::task::inputs::wake(
                server,
                parse::<jeeves_protocol::TaskWakeParams>(params, method)?,
            )
            .await?,
        ),
        methods::TASK_SUSPEND => {
            let p: TaskActionParams = parse(params, method)?;
            respond(crate::task::suspend(server, sink, p).await?)
        }
        methods::TASK_RESUME => {
            let p: TaskActionParams = parse(params, method)?;
            respond(crate::task::resume(server, sink, p).await?)
        }
        methods::TASK_CANCEL => {
            let p: TaskActionParams = parse(params, method)?;
            respond(crate::task::cancel(server, sink, p).await?)
        }
        methods::TASK_GIT_CHECKPOINT => {
            let p: jeeves_protocol::TaskGitCheckpointParams = parse(params, method)?;
            respond(crate::task::git_checkpoint::create(server, p).await?)
        }
        methods::TASK_GIT_CHECKPOINT_POLICY => {
            let p: TaskGetParams = parse(params, method)?;
            respond(crate::task::git_checkpoint::policy(server, &p.task_id).await?)
        }
        methods::TASK_GIT_CHECKPOINT_POLICY_SET => {
            let p: jeeves_protocol::TaskGitCheckpointPolicyParams = parse(params, method)?;
            respond(crate::task::git_checkpoint::set_policy(server, p).await?)
        }
        methods::TASK_INTEGRATE => {
            respond(crate::task::integration::integrate(server, parse(params, method)?).await?)
        }
        methods::TASK_RUNS => {
            let p: TaskGetParams = parse(params, method)?;
            respond(crate::task::runs(server, &p.task_id).await?)
        }
        methods::TASK_ARTIFACTS => {
            let p: jeeves_protocol::TaskArtifactsParams = parse(params, method)?;
            respond(crate::task::artifacts(server, &p.task_id, p.run_id.as_deref()).await?)
        }
        methods::TASK_FILE => respond(
            crate::task::files::read(
                server,
                parse::<jeeves_protocol::TaskFileParams>(params, method)?,
            )
            .await?,
        ),
        _ => Err(ErrorObject {
            code: codes::METHOD_NOT_FOUND,
            message: format!("unknown method '{method}'"),
            data: None,
        }),
    }
}

pub async fn rpc(server: &Server, method: &str, params: Value) -> Result<Value, String> {
    let (sink, mut receiver) = EventSink::channel();
    crate::handle(
        server,
        jeeves_protocol::JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: jeeves_protocol::RequestId::Number(1),
            method: method.into(),
            params: Some(params),
        },
        sink,
    )
    .await;
    while let Some(frame) = receiver.recv().await {
        match frame {
            crate::Frame::Response(JsonRpcMessage::Response(response)) => {
                return Ok(response.result);
            }
            crate::Frame::Response(JsonRpcMessage::Error(error)) => {
                return Err(error.error.message);
            }
            _ => (),
        }
    }
    Err("No RPC response".into())
}
