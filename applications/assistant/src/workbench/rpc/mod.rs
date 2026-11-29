//! JSON-RPC outlet: one request in, one response or notification stream out.
//!
//! Each domain under `rpc/` is a thin route file: parse `*Params` → call the owning module → wrap
//! into `*Response`. A route never holds business state; the turn is the one path that sends its own
//! response, because its notification ordering belongs to the turn.
mod approvals;
mod config;
mod connectors;
mod handshake;
mod hosts;
mod memory;
mod notices;
#[cfg(feature = "assistant")]
mod responsibility;
mod session;
mod tasks;
mod turns;

use jeeves_protocol::{
    ApprovalLogParams, ApprovalRespondParams, ConfigReadParams, ConfigReadResponse,
    ConfigWriteParams, ConfigWriteResponse, ErrorObject, JSONRPC_VERSION, JsonRpcError,
    JsonRpcMessage, JsonRpcRequest, JsonRpcResponse, MemoryForgetParams, MemoryForgetResponse,
    MemoryListEpisodesParams, MemoryListEpisodesResponse, MemoryListParams, MemoryListResponse,
    MemoryRememberParams, MemoryRememberResponse, MemorySearchParams, MemorySearchResponse,
    MessageRole, ModelInfo, ModelListParams, ModelListResponse, ModelProfilesParams,
    ModelRemoveParams, ModelRoutesSaveParams, ModelSaveParams, RequestId, ScheduleListParams,
    ScheduleRemoveParams, ScheduleSaveParams, ServerNotification, SessionCapabilitiesParams,
    SessionCapabilitiesResponse, SessionGetParams, SessionGetResponse, SessionListParams,
    SessionListResponse, SessionMessagesParams, SessionMessagesResponse, SessionUpdateParams,
    SessionUpdateResponse, SessionViewParams, TaskActionParams, TaskCreateParams, TaskGetParams,
    TurnFollowUpParams, TurnFollowUpResponse, TurnInterruptParams, TurnInterruptResponse,
    TurnListParams, TurnListResponse, TurnStartParams, TurnSteerParams, TurnSteerResponse,
    TurnSteeredNotification, TurnView, UsageSummaryParams, codes, methods,
};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::workbench::{EventSink, Server, narrow, rpc_error::internal, turn};

/// The product of one method: either a response body (wrapped and sent by handle),
/// or a declaration "I send it myself" (turn — it must finish all notifications before the response).
enum Outcome {
    Value(Value),
    SelfSent,
}

/// Handle one request. **A response is always sent out**: business errors go through JSON-RPC's
/// error object; they neither exit the process nor leave the client waiting until timeout.
pub async fn handle(server: &Server, request: JsonRpcRequest, sink: EventSink) {
    let id = request.id.clone();
    let message = match dispatch(server, &request.method, request.params.as_ref(), &id, &sink).await
    {
        Ok(Outcome::Value(result)) => JsonRpcMessage::Response(JsonRpcResponse {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id,
            result,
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

/// Every domain route claims its own methods; the first claim answers. What no route claims
/// reaches the memory center's own outlet, then the method-not-found error.
async fn dispatch(
    server: &Server,
    method: &str,
    params: Option<&Value>,
    request_id: &RequestId,
    sink: &EventSink,
) -> Result<Outcome, ErrorObject> {
    macro_rules! routes {
        ($($domain:ident),* $(,)?) => {
            $(
                if let Some(outcome) =
                    $domain::route(server, method, params, request_id, sink).await?
                {
                    return Ok(outcome);
                }
            )*
        };
    }
    #[cfg(feature = "assistant")]
    routes!(
        approvals,
        config,
        connectors,
        handshake,
        hosts,
        memory,
        notices,
        responsibility,
        session,
        tasks,
        turns
    );
    #[cfg(not(feature = "assistant"))]
    routes!(
        approvals, config, connectors, handshake, hosts, memory, notices, session, tasks, turns
    );
    match crate::workbench::memory_center::handle(server, method, params).await {
        Some(result) => result.map(Outcome::Value),
        None => Err(ErrorObject {
            code: codes::METHOD_NOT_FOUND,
            message: format!("unknown method '{method}'"),
            data: None,
        }),
    }
}

/// Default number of episodic memories returned: fewer than semantic memory, because "recall what
/// happened recently" does not need many items — more would dilute the context.
const EPISODE_HITS: u32 = 3;
/// Default number of rows for listing episodic memory. Different from `EPISODE_HITS`: that one is
/// "retrieval hits stuffed into the prompt", where more dilutes context; this is a list for humans, where fewer would be odd.
const EPISODE_LIMIT: u32 = 20;
const DEFAULT_TOP_K: u32 = 4;
const DEFAULT_LIMIT: u32 = 50;

/// Wrap a `*Response` into a JSON-RPC response.
fn respond<T: serde::Serialize>(value: T) -> Result<Outcome, ErrorObject> {
    let encoded = serde_json::to_value(value).map_err(internal)?;
    Ok(Outcome::Value(encoded))
}

/// When params is absent, parse as `{}` so all-Option `*Params` can take the Default path.
fn parse<T: DeserializeOwned>(params: Option<&Value>, method: &str) -> Result<T, ErrorObject> {
    let value = params.cloned().unwrap_or_else(|| serde_json::json!({}));
    serde_json::from_value(value).map_err(|e| ErrorObject {
        code: codes::INVALID_PARAMS,
        message: format!("{method} got bad parameters: {e}"),
        data: None,
    })
}

/// A session id that names nothing: a typo, or a row that was never created. The id goes into
/// the message because "which one" is the only thing the caller can act on.
fn no_such_session(id: &str) -> ErrorObject {
    ErrorObject {
        code: codes::INVALID_PARAMS,
        message: format!("No such session: {id}. Call session/main for the main conversation ID."),
        data: None,
    }
}

/// `session/update` accepts only an existing absolute working directory, as `turn/start` does.
fn checked_cwd(cwd: Option<&str>) -> Result<Option<String>, ErrorObject> {
    let Some(text) = cwd.map(str::trim).filter(|text| !text.is_empty()) else {
        return Ok(None);
    };
    let owned = Some(text.to_string());
    turn::resolve_turn_cwd(&owned)?;
    Ok(owned)
}

fn to_fact(row: jeeves_state::FactRow) -> jeeves_protocol::Fact {
    jeeves_protocol::Fact {
        id: narrow(row.id),
        subject: row.subject,
        content: row.content,
        source: row.source,
        kind: row.kind,
        created_at: iso_opt(row.created_at),
    }
}

fn to_episode(row: jeeves_state::EpisodeRow) -> jeeves_protocol::Episode {
    jeeves_protocol::Episode {
        id: narrow(row.id),
        happened_at: row.happened_at,
        summary: row.summary,
        created_at: iso_opt(row.created_at),
    }
}

fn to_session(row: jeeves_state::SessionRow) -> jeeves_protocol::SessionSummary {
    jeeves_protocol::SessionSummary {
        id: row.id,
        title: row.title,
        messages: narrow(row.messages),
        started_at: iso_opt(row.started_at),
        last_at: iso_opt(row.last_at),
        cwd: row.cwd,
    }
}

/// One row of `chat_log` → one protocol message.
///
/// Returns an `Option`: `MessageRole` is a closed set; roles it cannot recognize are **not carried
/// into the protocol** (forcing a value in would be a lie, and would waste the frontend's exhaustive `switch`).
fn to_message(row: jeeves_state::MessageRow) -> Option<jeeves_protocol::Message> {
    let role = match row.role.as_str() {
        "user" => MessageRole::User,
        "assistant" => MessageRole::Assistant,
        _ => return None,
    };
    Some(jeeves_protocol::Message {
        id: narrow(row.id),
        source: match row.source.as_str() {
            "task_decision" | "task_completion" => Some(row.source),
            key if key.starts_with("responsibility:") => Some(row.source),
            _ => None,
        },
        task_id: row.task_id,
        receipt_status: row.receipt_status,
        approval_decisions: crate::workbench::completion_delivery::approval_decisions(
            row.approval_decisions,
        ),
        role,
        content: row.content,
        at: iso(row.at),
        meta: row
            .meta
            .as_deref()
            .and_then(|raw| serde_json::from_str(raw).ok()),
    })
}

/// SQLite's `datetime('now')` → the ISO 8601 the protocol wants.
///
/// The db stores `2026-09-19 16:46:49`: UTC, but without a timezone marker and not ISO's `T`
/// separator. When a browser gets it, `new Date("2026-09-19 16:46:49")` is treated as **local time** —
/// in UTC+8 a full 8-hour shift. So `Z` is appended at this outlet, making it an unambiguous instant.
/// **The conversion happens only here**: what is stored stays untouched; everything going out is ISO.
///
/// `datetime('now')` is itself UTC, so appending `Z` is correct, not a guess.
///
/// Unrecognizable input is returned as-is — only a formatting layer; it must not be able to make the whole method error out.
fn iso(at: String) -> String {
    chrono::NaiveDateTime::parse_from_str(&at, "%Y-%m-%d %H:%M:%S")
        .map(|naive| {
            naive
                .and_utc()
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
        })
        .unwrap_or(at)
}

/// See `iso`. These time columns are nullable in the db.
fn iso_opt(at: Option<String>) -> Option<String> {
    at.map(iso)
}

#[cfg(test)]
#[path = "dispatch_tests.rs"]
mod dispatch_tests;
