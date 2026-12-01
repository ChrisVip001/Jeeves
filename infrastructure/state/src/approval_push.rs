//! Approval push: the single attempt a notice may claim per question and device, and the push
//! subscription a device grant carries.
use sqlx::{SqliteConnection, SqlitePool};

/// What one push attempt names: the question it is about, and the device grant that receives it.
#[derive(Clone, Copy)]
pub struct Attempt<'a> {
    pub task: &'a str,
    pub turn: &'a str,
    pub request: &'a str,
    pub version: i64,
    pub expires_at: i64,
    pub device: &'a str,
    pub grant: &'a str,
    pub generation: i32,
    pub push_sequence: i32,
}

/// The push subscription a device's grant currently carries: its grant id and sequence.
pub async fn subscription(
    conn: &mut SqliteConnection,
    device: &str,
) -> sqlx::Result<Option<(String, i32)>> {
    sqlx::query_as("SELECT grant_id,push_sequence FROM device_grants WHERE device_id=? AND push_sequence IS NOT NULL")
        .bind(device).fetch_optional(conn).await
}

/// Whether an unrevoked grant at this generation may review approvals.
pub async fn review_granted(
    conn: &mut SqliteConnection,
    device: &str,
    grant: &str,
    generation: i32,
) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM device_grants WHERE device_id=? AND grant_id=? AND generation=? AND revoked=0 AND EXISTS(SELECT 1 FROM json_each(capabilities) WHERE value='approvalReview'))")
        .bind(device).bind(grant).bind(generation).fetch_one(conn).await
}

/// Whether a push already went out for exactly this question to exactly this device.
pub async fn issued(
    conn: &mut SqliteConnection,
    grant: &str,
    task: &str,
    turn: &str,
    request: &str,
    version: i64,
) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM approval_push_attempts WHERE grant_id=? AND task_id=? AND turn_id=? AND request_id=? AND version=?)")
      .bind(grant).bind(task).bind(turn).bind(request).bind(version).fetch_one(conn).await
}

/// Whether the task a notice names is still running the turn the notice is about.
pub async fn on_current_turn(
    conn: &mut SqliteConnection,
    task: &str,
    turn: &str,
) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM agent_tasks WHERE id=? AND current_turn_id=?)")
        .bind(task)
        .bind(turn)
        .fetch_one(conn)
        .await
}

/// Drop the attempts that ran out, then claim this one. `false` when the question already
/// reached the device or the grant changed or lost review: the caller then sends nothing.
pub async fn claim(pool: &SqlitePool, attempt: &Attempt<'_>, now: i64) -> sqlx::Result<bool> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query("DELETE FROM approval_push_attempts WHERE expires_at<=?")
        .bind(now)
        .execute(&mut *tx)
        .await?;
    let claim = sqlx::query("INSERT INTO approval_push_attempts(grant_id,task_id,turn_id,request_id,version,expires_at)
      SELECT grant_id,?,?,?,?,? FROM device_grants WHERE device_id=? AND grant_id=? AND generation=? AND revoked=0 AND push_sequence=?
      AND EXISTS(SELECT 1 FROM json_each(capabilities) WHERE value='approvalReview') ON CONFLICT DO NOTHING")
        .bind(attempt.task).bind(attempt.turn).bind(attempt.request).bind(attempt.version).bind(attempt.expires_at)
        .bind(attempt.device).bind(attempt.grant).bind(attempt.generation).bind(attempt.push_sequence).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(claim.rows_affected() != 0)
}

/// The sequence a new subscription replaces. `None` when the grant may not carry a push
/// subscription: revoked, another generation, a stale sequence or no review capability.
pub async fn replaceable_subscription(
    conn: &mut SqliteConnection,
    device: &str,
    grant: &str,
    generation: i32,
    sequence: i32,
) -> sqlx::Result<Option<Option<i32>>> {
    sqlx::query_scalar("SELECT push_sequence FROM device_grants WHERE device_id=? AND grant_id=? AND generation=? AND revoked=0 AND last_sequence<? AND EXISTS (SELECT 1 FROM json_each(capabilities) WHERE value='approvalReview')")
        .bind(device).bind(grant).bind(generation).bind(sequence).fetch_optional(conn).await
}

pub async fn record_subscription(
    conn: &mut SqliteConnection,
    device: &str,
    sequence: i32,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE device_grants SET last_sequence=?,push_sequence=? WHERE device_id=?")
        .bind(sequence)
        .bind(sequence)
        .bind(device)
        .execute(conn)
        .await?;
    Ok(())
}

/// Forget the subscription a grant carries; `false` when it was already gone.
pub async fn clear_subscription(
    pool: &SqlitePool,
    grant: &str,
    sequence: i32,
) -> sqlx::Result<bool> {
    let updated = sqlx::query(
        "UPDATE device_grants SET push_sequence=NULL WHERE grant_id=? AND push_sequence=?",
    )
    .bind(grant)
    .bind(sequence)
    .execute(pool)
    .await?;
    Ok(updated.rows_affected() != 0)
}
