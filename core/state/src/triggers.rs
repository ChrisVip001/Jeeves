//! Leased trigger executions (`trigger_executions`): one durable row per occurrence.
use anyhow::{Result, ensure};
use sqlx::{SqliteConnection, SqlitePool};

/// Bind an occurrence to its assignment. Rebinding the same input is a no-op; a different
/// assignment for the same occurrence is refused.
pub async fn bind(conn: &mut SqliteConnection, key: &str, kind: &str, input: &str) -> Result<()> {
    let changed = sqlx::query(
        "INSERT INTO trigger_executions(wake_key,kind,input) VALUES(?,?,?)
        ON CONFLICT(wake_key) DO UPDATE SET input=excluded.input WHERE kind=excluded.kind AND input=excluded.input",
    )
    .bind(key)
    .bind(kind)
    .bind(input)
    .execute(conn)
    .await?;
    ensure!(
        changed.rows_affected() == 1,
        "Occurrence already bound to a different assignment"
    );
    Ok(())
}

/// Occurrences of one kind that are ready, prepared, or whose lease expired mid-flight.
pub async fn pending(pool: &SqlitePool, kind: &str) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar(
        "SELECT e.wake_key FROM trigger_executions e WHERE kind=? AND
        (phase IN ('ready','prepared') OR (phase IN ('leased','executing') AND lease_until<=unixepoch()))
        AND (kind='cron' OR EXISTS(SELECT 1 FROM personal_ops_responsibility_runs r WHERE r.wake_key=e.wake_key AND r.status='preparing'))
        ORDER BY e.rowid LIMIT 64",
    )
    .bind(kind)
    .fetch_all(pool)
    .await?)
}

/// Take a 30 second lease. Returns the new generation, or None when someone else holds it.
pub async fn claim(pool: &SqlitePool, key: &str) -> Result<Option<i64>> {
    Ok(sqlx::query_scalar(
        "UPDATE trigger_executions SET phase='leased',generation=generation+1,lease_until=unixepoch()+30
        WHERE wake_key=? AND (phase='ready' OR (phase='leased' AND lease_until<=unixepoch())) RETURNING generation",
    )
    .bind(key)
    .fetch_optional(pool)
    .await?)
}

/// Move a held lease into the executing phase.
pub async fn start(pool: &SqlitePool, key: &str, generation: i64) -> Result<bool> {
    Ok(sqlx::query(
        "UPDATE trigger_executions SET phase='executing',started_ms=CAST(unixepoch('subsec')*1000 AS INTEGER) WHERE wake_key=? AND generation=? AND phase='leased' AND lease_until>unixepoch()",
    )
    .bind(key)
    .bind(generation)
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

/// Extend an executing lease. A responsibility occurrence also needs its authorization to still
/// hold and its preparation to have started within the last 90 seconds.
pub async fn renew(pool: &SqlitePool, key: &str, generation: i64) -> Result<bool> {
    Ok(sqlx::query(
        "UPDATE trigger_executions SET lease_until=unixepoch()+30 WHERE wake_key=? AND generation=? AND phase='executing' AND lease_until>unixepoch()
        AND (kind='cron' OR EXISTS(SELECT 1 FROM wake_inbox w JOIN personal_ops_responsibilities r ON w.target_task='responsibility:'||r.id
            WHERE w.source_key=trigger_executions.wake_key AND w.state='pending' AND r.status='active' AND r.revision=w.responsibility_revision AND r.expires_ms>unixepoch('subsec')*1000
            AND started_ms>(unixepoch('subsec')-90)*1000))",
    )
    .bind(key)
    .bind(generation)
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

/// Store the result of the generation that still owns the lease.
pub async fn prepare(pool: &SqlitePool, key: &str, generation: i64, result: &str) -> Result<bool> {
    Ok(sqlx::query(
        "UPDATE trigger_executions SET phase='prepared',result=? WHERE wake_key=? AND generation=? AND phase='executing' AND lease_until>unixepoch()",
    )
    .bind(result)
    .bind(key)
    .bind(generation)
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

/// An expired dispatched attempt is never retried: record `review` as its result, unless a full
/// cron reply was already kept, which then wins.
pub async fn interrupt_expired(pool: &SqlitePool, key: &str, review: &str) -> Result<()> {
    sqlx::query(
        "UPDATE trigger_executions SET phase='prepared',result=CASE WHEN completed_reply IS NULL THEN ? ELSE json_object('Body',json_object('body',completed_reply,'tools',0)) END
            WHERE wake_key=? AND phase='executing' AND lease_until<=unixepoch()",
    )
    .bind(review)
    .bind(key)
    .execute(pool)
    .await?;
    Ok(())
}

/// Consume a prepared result inside the caller's transaction.
pub async fn take_prepared_on(conn: &mut SqliteConnection, key: &str) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "UPDATE trigger_executions SET phase='settled' WHERE wake_key=? AND phase='prepared' RETURNING result",
    )
    .bind(key)
    .fetch_optional(conn)
    .await?)
}
