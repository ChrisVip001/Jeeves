//! Sessions HTTP endpoints.

use super::failed;
use crate::ops::AppServer;
use axum::Json;
use axum::extract::{Extension, Query};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use jeeves_protocol::{
    ApprovalRespondParams, ApprovalRespondResponse, SessionGetParams, SessionGetResponse,
    SessionMessagesParams, SessionMessagesResponse, SessionUpdateParams, SessionUpdateResponse,
    TurnFollowUpParams, TurnFollowUpResponse, TurnInterruptParams, TurnInterruptResponse,
    TurnListParams, TurnListResponse, TurnSteerParams, TurnSteerResponse, methods,
};
use std::sync::Arc;

/// `GET /api/session?sessionId=…&cursor=…&limit=…` — what one session said.
///
/// Why not in `/api/data`: that screen is an **overview**, fully refreshed every 15 seconds,
/// answering "what is the state now". This is **history** — per session, paged upward;
/// paging should not re-fetch config and memory along with it.
///
/// Query params reuse the protocol's `SessionMessagesParams` (**no second
/// shape**), so the URL carries exactly `sessionId` / `cursor` / `limit`;
/// which one is required is decided by that type, not rewritten here.
pub async fn session(
    Extension(app): Extension<Arc<AppServer>>,
    Query(params): Query<SessionMessagesParams>,
) -> Response {
    let payload = serde_json::to_value(&params).expect("SessionMessagesParams always serialises");
    match app
        .request::<SessionMessagesResponse>(methods::SESSION_MESSAGES, payload)
        .await
    {
        Ok(page) => Json(page).into_response(),
        Err(error) => failed(StatusCode::BAD_GATEWAY, error),
    }
}

/// `GET /api/session/meta?sessionId=` — one session's record (name, working directory, count).
///
/// Separate from `/api/session` on purpose: that one pages *messages*, and answering "which
/// folder does this conversation write into" must not drag a conversation out of the database.
pub async fn session_meta(
    Extension(app): Extension<Arc<AppServer>>,
    Query(params): Query<SessionGetParams>,
) -> Response {
    let payload = serde_json::to_value(&params).expect("SessionGetParams always serialises");
    match app
        .request::<SessionGetResponse>(methods::SESSION_GET, payload)
        .await
    {
        Ok(response) => Json(response).into_response(),
        Err(error) => failed(StatusCode::OK, error),
    }
}

/// `POST /api/session/update` — rename, or rebind the working directory ("" clears).
pub async fn session_update(
    Extension(app): Extension<Arc<AppServer>>,
    Json(params): Json<SessionUpdateParams>,
) -> Response {
    let payload = serde_json::to_value(&params).expect("SessionUpdateParams always serialises");
    match app
        .request::<SessionUpdateResponse>(methods::SESSION_UPDATE, payload)
        .await
    {
        Ok(response) => Json(response).into_response(),
        Err(error) => failed(StatusCode::OK, error),
    }
}

/// `GET /api/turns?sessionId=…` — which turns are running right now.
///
/// The page cannot answer this from `busy` alone: another device may be the one running the
/// turn, and after a reload the tab has no memory of it. Absent `sessionId` = the whole home.
pub async fn turns(
    Extension(app): Extension<Arc<AppServer>>,
    Query(params): Query<TurnListParams>,
) -> Response {
    let payload = serde_json::to_value(&params).expect("TurnListParams always serialises");
    match app
        .request::<TurnListResponse>(methods::TURN_LIST, payload)
        .await
    {
        Ok(response) => Json(response).into_response(),
        Err(error) => failed(StatusCode::BAD_GATEWAY, error),
    }
}

/// `POST /api/turn/steer` — add a sentence to the turn already running in this conversation.
///
/// Not a second `turn/start`: that one is refused while a turn runs, and cancelling first would
/// throw away tool work that already happened. The addition is accepted now and folded in at the
/// loop's next iteration boundary.
pub async fn steer(
    Extension(app): Extension<Arc<AppServer>>,
    Json(params): Json<TurnSteerParams>,
) -> Response {
    let payload = serde_json::to_value(&params).expect("TurnSteerParams always serialises");
    match app
        .request::<TurnSteerResponse>(methods::TURN_STEER, payload)
        .await
    {
        Ok(response) => Json(response).into_response(),
        Err(error) => failed(StatusCode::OK, error),
    }
}

/// `POST /api/turn/follow-up` — queue a message for **after** the turn in flight.
///
/// The difference from `steer` is what the person meant: steer is "and also, while you are at
/// it"; this is "when you are done". It becomes its own turn, so it keeps its own rounds and
/// budget, and it runs even if this page is closed.
pub async fn follow_up(
    Extension(app): Extension<Arc<AppServer>>,
    Json(params): Json<TurnFollowUpParams>,
) -> Response {
    let payload = serde_json::to_value(&params).expect("TurnFollowUpParams always serialises");
    match app
        .request::<TurnFollowUpResponse>(methods::TURN_FOLLOW_UP, payload)
        .await
    {
        Ok(response) => Json(response).into_response(),
        Err(error) => failed(StatusCode::OK, error),
    }
}

pub async fn approval(
    Extension(app): Extension<Arc<AppServer>>,
    Json(params): Json<ApprovalRespondParams>,
) -> Response {
    let payload = serde_json::to_value(&params).expect("ApprovalRespondParams always serialises");
    match app
        .request::<ApprovalRespondResponse>(methods::APPROVAL_RESPOND, payload)
        .await
    {
        Ok(response) => Json(response).into_response(),
        Err(error) => failed(StatusCode::OK, error),
    }
}

/// `POST /api/interrupt` — stop a turn that is running.
///
/// The payload is the protocol's `TurnInterruptParams` (**there is no second shape**); the
/// front end takes the turnId from the `turnStarted` event — it is that turn's only handle.
/// Too late (the turn already ended) → `interrupted: false`, and the front end says so
/// instead of pretending something was stopped.
pub async fn interrupt(
    Extension(app): Extension<Arc<AppServer>>,
    Json(params): Json<TurnInterruptParams>,
) -> Response {
    let payload = serde_json::to_value(&params).expect("TurnInterruptParams always serialises");
    match app
        .request::<TurnInterruptResponse>(methods::TURN_INTERRUPT, payload)
        .await
    {
        Ok(response) => Json(response).into_response(),
        Err(error) => failed(StatusCode::OK, error),
    }
}
