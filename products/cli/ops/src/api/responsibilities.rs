//! Human cockpit controls. The app-server validates and owns the authorization.
use super::preferences::relay;
use crate::AppServer;
use axum::{Json, extract::Extension, response::Response};
use jeeves_protocol::{ResponsibilityListResponse, ResponsibilityView, methods};
use serde_json::{Value, json};
use std::sync::Arc;

rpc_handlers! {
    list() => RESPONSIBILITY_LIST: ResponsibilityListResponse;
}

pub async fn reviews(Extension(app): Extension<Arc<AppServer>>) -> Response {
    relay::<Vec<jeeves_protocol::ResponsibilityReview>>(
        &app,
        methods::RESPONSIBILITY_REVIEWS,
        json!({}),
    )
    .await
}
rpc_handlers! {
    decide(Json<jeeves_protocol::ResponsibilityDecision>) => RESPONSIBILITY_DECIDE: bool;
}

pub async fn sample(
    Extension(app): Extension<Arc<AppServer>>,
    Json(body): Json<Value>,
) -> Response {
    relay::<String>(&app, methods::RESPONSIBILITY_SAMPLE, body).await
}

pub async fn prepare(
    Extension(app): Extension<Arc<AppServer>>,
    Json(body): Json<Value>,
) -> Response {
    relay::<jeeves_protocol::ResponsibilityContract>(&app, methods::RESPONSIBILITY_PREPARE, body)
        .await
}

pub async fn amend(Extension(app): Extension<Arc<AppServer>>, Json(body): Json<Value>) -> Response {
    relay::<ResponsibilityView>(&app, methods::RESPONSIBILITY_AMEND, body).await
}

pub async fn register(
    Extension(app): Extension<Arc<AppServer>>,
    Json(body): Json<Value>,
) -> Response {
    relay::<ResponsibilityView>(&app, methods::RESPONSIBILITY_REGISTER, body).await
}

pub async fn set_paused(
    Extension(app): Extension<Arc<AppServer>>,
    Json(body): Json<Value>,
) -> Response {
    relay::<ResponsibilityView>(&app, methods::RESPONSIBILITY_SET_PAUSED, body).await
}

pub async fn reports(
    Extension(app): Extension<Arc<AppServer>>,
    axum::extract::Query(params): axum::extract::Query<
        jeeves_protocol::ResponsibilityReportsParams,
    >,
) -> Response {
    relay::<jeeves_protocol::ResponsibilityReportsResponse>(
        &app,
        methods::RESPONSIBILITY_REPORTS,
        json!(params),
    )
    .await
}
