//! Pair and revoke through the operator transport. Reports carry their own device proof.
use super::preferences::relay;
use crate::{AppServer, Gate};
use axum::{
    Json,
    extract::{Extension, Query, State},
    response::Response,
};
use jeeves_protocol::*;
use serde_json::json;
use std::sync::Arc;

rpc_handlers! {
    list() => DEVICE_LIST: DeviceListResponse;
    pair(Json<DevicePairParams>) => DEVICE_PAIR: DeviceGrantView;
    revoke(Json<DeviceRevokeParams>) => DEVICE_REVOKE: DeviceGrantView;
}
pub async fn report(State(gate): State<Gate>, Json(p): Json<DeviceReportParams>) -> Response {
    relay::<DeviceReportResponse>(&gate.app(), methods::DEVICE_REPORT, json!(p)).await
}

#[derive(serde::Deserialize)]
pub struct NoticeProof {
    signature: String,
}
pub async fn notice(
    Extension(app): Extension<Arc<AppServer>>,
    Query(notice): Query<ApprovalNoticeParams>,
    Query(proof): Query<NoticeProof>,
) -> Response {
    let p = ApprovalNoticeCheckParams {
        notice,
        signature: proof.signature,
    };
    relay::<ApprovalNoticeView>(&app, methods::APPROVAL_NOTICE, json!(p)).await
}
rpc_handlers! {
    decision(Json<ApprovalNoticeDecisionParams>) => APPROVAL_NOTICE_DECISION: ApprovalRespondResponse;
    subscribe(Json<ApprovalPushSubscribeParams>) => APPROVAL_PUSH_SUBSCRIBE: DeviceReportResponse;
    push_key() => APPROVAL_PUSH_KEY: ApprovalPushKeyResponse;
}
