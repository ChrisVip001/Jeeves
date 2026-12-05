//! Operator RPCs manage public keys. A device can only report its own granted capability, and a
//! paired device reviews the live approval it was notified about.
use super::approval_push::PushHost;
use crate::{
    Server,
    rpc_error::{internal, invalid},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use jeeves_protocol::{
    ApprovalNoticeCheckParams, ApprovalNoticeDecisionParams, ApprovalNoticeParams,
    ApprovalNoticeStatus, ApprovalNoticeView, ApprovalRespondResponse, DeviceCapability,
    DeviceGrantView, DeviceListResponse, DevicePairParams, DeviceReportParams,
    DeviceReportResponse, DeviceRevokeParams, ErrorObject, PendingApprovalView, RememberScope,
};
use jeeves_state::{
    approval_push as push,
    devices::{self, DeviceGrant},
};
use ring::signature::{ED25519, UnparsedPublicKey};
use sqlx::SqlitePool;

fn public_key(id: &str) -> Result<[u8; 32], ErrorObject> {
    let mut key = [0; 32];
    if id.len() != 44 || STANDARD.decode_slice(id, &mut key).ok() != Some(key.len()) {
        return Err(invalid("Expected a base64-encoded Ed25519 public key"));
    }
    Ok(key)
}

/// The exact bytes a report signs. Kept next to the verifier so a paired device and a test
/// cannot drift onto different shapes of the same contract.
pub(crate) fn report_payload(
    device_id: &str,
    grant_id: &str,
    generation: i32,
    capability: &DeviceCapability,
    sequence: i32,
) -> Result<Vec<u8>, ErrorObject> {
    serde_json::to_vec(&(
        "jeeves.device.report.v1",
        device_id,
        grant_id,
        generation,
        capability,
        sequence,
    ))
    .map_err(internal)
}

fn view(row: DeviceGrant) -> Result<DeviceGrantView, ErrorObject> {
    Ok(DeviceGrantView {
        device_id: row.device_id,
        grant_id: row.grant_id,
        generation: row.generation,
        capabilities: serde_json::from_str(&row.capabilities).map_err(internal)?,
        revoked: row.revoked,
        last_sequence: row.last_sequence,
    })
}

pub async fn list(pool: &SqlitePool) -> Result<DeviceListResponse, ErrorObject> {
    let devices = devices::list(pool)
        .await
        .map_err(internal)?
        .into_iter()
        .map(view)
        .collect::<Result<_, _>>()?;
    Ok(DeviceListResponse { devices })
}

pub async fn pair(
    push: &PushHost,
    mut p: DevicePairParams,
) -> Result<DeviceGrantView, ErrorObject> {
    public_key(&p.device_id)?;
    if p.capabilities.is_empty() {
        return Err(invalid("Select at least one device capability"));
    }
    p.capabilities.sort_unstable();
    p.capabilities.dedup();
    let caps = serde_json::to_string(&p.capabilities).map_err(internal)?;
    let mut tx = push
        .pool()
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(internal)?;
    let previous = push::subscription(&mut tx, &p.device_id)
        .await
        .map_err(internal)?;
    let row = devices::pair(&mut tx, &p.device_id, p.expected_generation, &caps)
        .await
        .map_err(internal)?
        .ok_or_else(|| invalid("Device grant changed; reload the device list"))?;
    tx.commit().await.map_err(internal)?;
    if let Some((grant, seq)) = previous {
        push.forget(&grant, seq);
    }
    view(row)
}

pub async fn revoke(
    push: &PushHost,
    p: DeviceRevokeParams,
) -> Result<DeviceGrantView, ErrorObject> {
    let mut tx = push
        .pool()
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(internal)?;
    let previous = push::subscription(&mut tx, &p.device_id)
        .await
        .map_err(internal)?;
    let row = devices::revoke(&mut tx, &p.device_id, p.expected_generation)
        .await
        .map_err(internal)?
        .ok_or_else(|| invalid("No active device grant at this generation"))?;
    tx.commit().await.map_err(internal)?;
    if let Some((grant, seq)) = previous {
        push.forget(&grant, seq);
    }
    view(row)
}

pub async fn report(
    pool: &SqlitePool,
    p: DeviceReportParams,
) -> Result<DeviceReportResponse, ErrorObject> {
    let denied = || invalid("Device report denied");
    let key = public_key(&p.device_id)?;
    let mut signature = [0; 64];
    if p.signature.len() != 88
        || STANDARD.decode_slice(&p.signature, &mut signature).ok() != Some(signature.len())
    {
        return Err(denied());
    }
    let payload = report_payload(
        &p.device_id,
        &p.grant_id,
        p.generation,
        &p.capability,
        p.sequence,
    )?;
    UnparsedPublicKey::new(&ED25519, key)
        .verify(&payload, &signature)
        .map_err(|_| denied())?;
    let cap = serde_json::to_string(&p.capability).map_err(internal)?;
    if !devices::report(
        pool,
        &p.device_id,
        &p.grant_id,
        p.generation,
        &cap,
        p.sequence,
    )
    .await
    .map_err(internal)?
    {
        return Err(denied());
    }
    Ok(DeviceReportResponse {
        sequence: p.sequence,
    })
}

fn signed(p: &ApprovalNoticeParams, approved: Option<bool>, proof: &str) -> bool {
    if p.device_id.len() != 44 || proof.len() != 88 {
        return false;
    }
    let (Ok(key), Ok(signature)) = (STANDARD.decode(&p.device_id), STANDARD.decode(proof)) else {
        return false;
    };
    let payload = serde_json::json!([
        "jeeves.approval.notice.v1",
        p.device_id,
        p.grant_id,
        p.generation,
        p.task_id,
        p.turn_id,
        p.approval_request_id,
        p.approval_version,
        approved
    ]);
    UnparsedPublicKey::new(&ED25519, key)
        .verify(payload.to_string().as_bytes(), &signature)
        .is_ok()
}
pub async fn notice(
    server: &Server,
    check: ApprovalNoticeCheckParams,
) -> Result<ApprovalNoticeView, ErrorObject> {
    let unavailable = |status| ApprovalNoticeView {
        status,
        approval: None,
    };
    let p = check.notice;
    if !signed(&p, None, &check.signature) {
        return Ok(unavailable(ApprovalNoticeStatus::Revoked));
    }
    let mut conn = server.engine.pool.acquire().await.map_err(internal)?;
    if !push::review_granted(&mut conn, &p.device_id, &p.grant_id, p.generation)
        .await
        .map_err(internal)?
    {
        return Ok(unavailable(ApprovalNoticeStatus::Revoked));
    }
    if !push::issued(
        &mut conn,
        &p.grant_id,
        &p.task_id,
        &p.turn_id,
        &p.approval_request_id,
        i64::from(p.approval_version),
    )
    .await
    .map_err(internal)?
    {
        return Ok(unavailable(ApprovalNoticeStatus::Expired));
    }
    drop(conn);
    let Some(task) = server
        .engine
        .tasks
        .by_turn(&p.turn_id)
        .await
        .map_err(internal)?
        .filter(|task| task.id == p.task_id)
    else {
        return Ok(unavailable(ApprovalNoticeStatus::Expired));
    };
    let Some((_, session_id, _)) = server
        .active_turns(None)
        .into_iter()
        .find(|(turn, _, _)| turn == &p.turn_id)
    else {
        return Ok(unavailable(ApprovalNoticeStatus::Expired));
    };
    let owner_session_id = server
        .host
        .permissions
        .owner(&session_id)
        .map_err(internal)?;
    let task = crate::task::view(server, &task).await?;
    let mut conn = server.engine.pool.acquire().await.map_err(internal)?;
    if !push::review_granted(&mut conn, &p.device_id, &p.grant_id, p.generation)
        .await
        .map_err(internal)?
    {
        return Ok(unavailable(ApprovalNoticeStatus::Revoked));
    }
    let Some(request) = server.sessions.push.live(&p)? else {
        return Ok(unavailable(ApprovalNoticeStatus::Expired));
    };
    Ok(ApprovalNoticeView {
        status: ApprovalNoticeStatus::Pending,
        approval: Some(PendingApprovalView {
            task: Some(task),
            session_id,
            owner_session_id,
            request,
            restored: false,
        }),
    })
}

pub async fn decision(
    server: &Server,
    p: ApprovalNoticeDecisionParams,
) -> Result<ApprovalRespondResponse, ErrorObject> {
    let mut tx = server
        .engine
        .pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(internal)?;
    let n = &p.notice;
    let matches = push::on_current_turn(&mut tx, &n.task_id, &n.turn_id)
        .await
        .map_err(internal)?;
    let accepted = signed(n, Some(p.approved), &p.signature)
        && matches
        && push::issued(
            &mut tx,
            &n.grant_id,
            &n.task_id,
            &n.turn_id,
            &n.approval_request_id,
            i64::from(n.approval_version),
        )
        .await
        .map_err(internal)?
        && push::review_granted(&mut tx, &n.device_id, &n.grant_id, n.generation)
            .await
            .map_err(internal)?
        && server.sessions.push.live(n)?.is_some()
        && server.answer_approval_as(
            &n.turn_id,
            &n.approval_request_id,
            p.approved,
            RememberScope::Once,
            &format!("pwa:{}", n.grant_id),
        );
    tx.commit().await.map_err(internal)?;
    Ok(ApprovalRespondResponse {
        accepted,
        answered_by: None,
    })
}
