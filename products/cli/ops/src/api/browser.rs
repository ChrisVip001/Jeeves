//! Authenticated, typed transport only; browser policy lives in app-server.
use super::preferences::relay;
use crate::AppServer;
use axum::{Json, extract::Extension, response::Response};
use jeeves_protocol::*;
use serde_json::json;
use std::sync::Arc;

rpc_handlers! {
    list(Query<BrowserListParams>) => BROWSER_LIST: BrowserListResponse;
    start(Json<BrowserStartParams>) => BROWSER_START: BrowserSessionView;
    control(Json<BrowserControlParams>) => BROWSER_CONTROL: BrowserSessionView;
    frame(Query<TaskGetParams>) => BROWSER_FRAME: BrowserFrameResponse;
    executor_status() => EXECUTOR_CONTROL: ExecutorControlView;
}
pub async fn stop(
    Extension(app): Extension<Arc<AppServer>>,
    Json(_): Json<serde_json::Map<String, serde_json::Value>>,
) -> Response {
    relay::<ExecutorControlView>(&app, methods::EXECUTOR_STOP, json!({})).await
}
rpc_handlers! {
    release(Json<ExecutorReleaseParams>) => EXECUTOR_RELEASE: ExecutorControlView;
    input(Json<BrowserHumanInputParams>) => BROWSER_INPUT: BrowserFrameResponse;
    downloads(Query<TaskGetParams>) => BROWSER_DOWNLOADS: BrowserDownloadsResponse;
    download(Json<BrowserDownloadParams>) => BROWSER_DOWNLOAD: BrowserDownloadsResponse;
}
