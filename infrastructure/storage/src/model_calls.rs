//! The journal of model invocations: one `model_requests` row per call and one
//! `model_attempts` row per transport attempt.
use sqlx::SqlitePool;

/// Who a model call belongs to. `task` falls back to the run's task when absent.
pub struct RequestOwner<'a> {
    pub session: &'a str,
    pub turn: &'a str,
    pub task: Option<&'a str>,
    pub run: Option<&'a str>,
    pub purpose: &'a str,
    pub provider: &'a str,
    pub model: &'a str,
    /// The first target's request id when this call is a fallback of an earlier one.
    pub logical_request_id: Option<i64>,
}

/// Open a request row in flight. Execution calls also bind the checkpoint's current round.
pub async fn open_request(pool: &SqlitePool, owner: &RequestOwner<'_>) -> sqlx::Result<i64> {
    sqlx::query_scalar(
        "INSERT INTO model_requests(session_id,turn_id,task_id,run_id,round_id,purpose,provider,model,logical_request_id)
         VALUES(?,?,COALESCE(?,(SELECT task_id FROM task_runs WHERE id=?)),?,(SELECT round_id FROM turn_checkpoints WHERE turn_id=? AND run_id IS ? AND ?='execution'),?,?,?,?)
         RETURNING id",
    )
    .bind(owner.session)
    .bind(owner.turn)
    .bind(owner.task)
    .bind(owner.run)
    .bind(owner.run)
    .bind(owner.turn)
    .bind(owner.run)
    .bind(owner.purpose)
    .bind(owner.purpose)
    .bind(owner.provider)
    .bind(owner.model)
    .bind(owner.logical_request_id)
    .fetch_one(pool)
    .await
}

/// Token counts the provider reported, when the call completed with complete usage.
pub struct ReportedUsage {
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read: i64,
    pub cache_creation: i64,
}

/// Close a request that is still in flight; a request already closed is left alone.
pub async fn finish_request(
    pool: &SqlitePool,
    id: i64,
    termination: Option<&str>,
    usage: Option<&ReportedUsage>,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE model_requests SET termination=?,input_tokens=?,output_tokens=?,cache_read=?,cache_creation=? WHERE id=? AND termination='in_flight'")
        .bind(termination)
        .bind(usage.map(|u| u.input_tokens))
        .bind(usage.map(|u| u.output_tokens))
        .bind(usage.map(|u| u.cache_read))
        .bind(usage.map(|u| u.cache_creation))
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// A caller dropped the call before it finished.
pub async fn interrupt_request(pool: &SqlitePool, id: i64) -> sqlx::Result<()> {
    sqlx::query("UPDATE model_requests SET termination='interrupted' WHERE id=? AND termination='in_flight'")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Record that a transport attempt is about to leave. Returns the attempt id.
pub async fn begin_attempt(pool: &SqlitePool, request_id: i64) -> sqlx::Result<i64> {
    sqlx::query_scalar("INSERT INTO model_attempts(request_id) VALUES(?) RETURNING id")
        .bind(request_id)
        .fetch_one(pool)
        .await
}

/// Record how an attempt ended: an HTTP status, or a network error when there is none.
pub async fn attempt_received(pool: &SqlitePool, id: i64, status: Option<u16>) -> sqlx::Result<()> {
    sqlx::query("UPDATE model_attempts SET transport_state=?,http_status=? WHERE id=?")
        .bind(if status.is_some() {
            "response"
        } else {
            "network_error"
        })
        .bind(status.map(i64::from))
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}
