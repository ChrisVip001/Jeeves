//! Shared result shapes, parsing and wire conversions for the thin route files.
pub(super) use jeeves_engine_host::workbench::rpc_error::internal;
use jeeves_engine_host::workbench::turn;
pub(super) use jeeves_protocol::{
    ApprovalLogParams, ApprovalRespondParams, ConfigReadParams, ConfigReadResponse,
    ConfigWriteParams, ConfigWriteResponse, ErrorObject, MemoryForgetParams, MemoryForgetResponse,
    MemoryListEpisodesParams, MemoryListEpisodesResponse, MemoryListParams, MemoryListResponse,
    MemoryRememberParams, MemoryRememberResponse, MemorySearchParams, MemorySearchResponse,
    MessageRole, ModelInfo, ModelListParams, ModelListResponse, ModelProfilesParams,
    ModelRemoveParams, ModelRoutesSaveParams, ModelSaveParams, ServerNotification,
    SessionCapabilitiesParams, SessionCapabilitiesResponse, SessionGetParams, SessionGetResponse,
    SessionListParams, SessionListResponse, SessionMessagesParams, SessionMessagesResponse,
    SessionUpdateParams, SessionUpdateResponse, SessionViewParams, TaskActionParams,
    TaskCreateParams, TaskGetParams, TurnFollowUpParams, TurnFollowUpResponse, TurnInterruptParams,
    TurnInterruptResponse, TurnListParams, TurnListResponse, TurnStartParams, TurnSteerParams,
    TurnSteerResponse, TurnSteeredNotification, TurnView, UsageSummaryParams, codes, methods,
};
#[cfg(feature = "assistant")]
pub(super) use jeeves_protocol::{ScheduleListParams, ScheduleRemoveParams, ScheduleSaveParams};
use serde::de::DeserializeOwned;
pub(super) use serde_json::Value;

pub(super) enum Outcome {
    Value(Value),
    SelfSent,
}

/// Default number of episodic memories returned: fewer than semantic memory, because "recall what
/// happened recently" does not need many items — more would dilute the context.
pub(super) const EPISODE_HITS: u32 = 3;
/// Default number of rows for listing episodic memory. Different from `EPISODE_HITS`: that one is
/// "retrieval hits stuffed into the prompt", where more dilutes context; this is a list for humans, where fewer would be odd.
pub(super) const EPISODE_LIMIT: u32 = 20;
pub(super) const DEFAULT_TOP_K: u32 = 4;
pub(super) const DEFAULT_LIMIT: u32 = 50;

/// Wrap a `*Response` into a JSON-RPC response.
pub(super) fn respond<T: serde::Serialize>(value: T) -> Result<Outcome, ErrorObject> {
    let encoded = serde_json::to_value(value).map_err(internal)?;
    Ok(Outcome::Value(encoded))
}

/// When params is absent, parse as `{}` so all-Option `*Params` can take the Default path.
pub(super) fn parse<T: DeserializeOwned>(
    params: Option<&Value>,
    method: &str,
) -> Result<T, ErrorObject> {
    let value = params.cloned().unwrap_or_else(|| serde_json::json!({}));
    serde_json::from_value(value).map_err(|e| ErrorObject {
        code: codes::INVALID_PARAMS,
        message: format!("{method} got bad parameters: {e}"),
        data: None,
    })
}

/// A session id that names nothing: a typo, or a row that was never created. The id goes into
/// the message because "which one" is the only thing the caller can act on.
pub(super) fn no_such_session(id: &str) -> ErrorObject {
    ErrorObject {
        code: codes::INVALID_PARAMS,
        message: format!("No such session: {id}. Call session/main for the main conversation ID."),
        data: None,
    }
}

/// `session/update` accepts only an existing absolute working directory, as `turn/start` does.
pub(super) fn checked_cwd(cwd: Option<&str>) -> Result<Option<String>, ErrorObject> {
    let Some(text) = cwd.map(str::trim).filter(|text| !text.is_empty()) else {
        return Ok(None);
    };
    let owned = Some(text.to_string());
    turn::resolve_turn_cwd(&owned)?;
    Ok(owned)
}
