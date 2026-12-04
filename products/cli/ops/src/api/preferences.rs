//! Typed, authenticated HTTP adapters for shared desktop/Web controls.
use super::failed;
use crate::AppServer;
use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use jeeves_protocol::{
    ConfigReadResponse, ConfigWriteParams, ConfigWriteResponse, ModelListResponse,
    SessionPermissionGetParams, SessionPermissionResponse, SessionPermissionSetParams,
};
use serde::de::DeserializeOwned;
use serde_json::Value;

pub(super) async fn relay<T: DeserializeOwned + serde::Serialize>(
    app: &AppServer,
    method: &str,
    params: Value,
) -> Response {
    match app.request::<T>(method, params).await {
        Ok(response) => Json(response).into_response(),
        Err(error) => failed(StatusCode::BAD_REQUEST, error),
    }
}
rpc_handlers! {
    permission_get(Query<SessionPermissionGetParams>) => SESSION_PERMISSION_GET: SessionPermissionResponse;
    permission_set(Json<SessionPermissionSetParams>) => SESSION_PERMISSION_SET: SessionPermissionResponse;
    config_get() => CONFIG_READ: ConfigReadResponse;
    config_set(Json<ConfigWriteParams>) => CONFIG_WRITE: ConfigWriteResponse;
    /// `POST /api/memory/remember`: the first-run wizard writes what the owner says about themself.
    remember(Json<jeeves_protocol::MemoryRememberParams>) => MEMORY_REMEMBER: jeeves_protocol::MemoryRememberResponse;
    model_catalog() => MODEL_LIST: ModelListResponse;
    session_capabilities(Json<jeeves_protocol::SessionCapabilitiesParams>) => SESSION_CAPABILITIES: jeeves_protocol::SessionCapabilitiesResponse;
    main_session() => SESSION_MAIN: jeeves_protocol::SessionNewResponse;
    pending_approvals(Query<jeeves_protocol::ApprovalPendingParams>) => APPROVAL_PENDING: jeeves_protocol::ApprovalPendingResponse;
}
