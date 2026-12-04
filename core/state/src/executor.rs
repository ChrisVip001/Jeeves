//! The one operator latch per Runtime: a stop freezes every executor and preserves each task's
//! browser hold for a human to reopen. Releasing never replays input.
use anyhow::Result;
use sqlx::SqlitePool;

pub async fn control(pool: &SqlitePool) -> Result<(bool, i32)> {
    Ok(
        sqlx::query_as("SELECT stopped,generation FROM executor_control WHERE id=1")
            .fetch_one(pool)
            .await?,
    )
}

pub async fn stop_all(pool: &SqlitePool) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let changed = sqlx::query(
        "UPDATE executor_control SET stopped=1,generation=generation+1 WHERE id=1 AND stopped=0",
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if changed == 1 {
        sqlx::query("INSERT OR IGNORE INTO computer_use_browser_holds(task_id,url,title,origins_json)
                     SELECT task_id,url,title,origins_json FROM computer_use_browser_sessions WHERE status NOT IN ('closed','needsAttention')")
            .execute(&mut *tx).await?;
        sqlx::query("UPDATE computer_use_browser_sessions SET status='needsAttention', generation=generation+1, observed_at=NULL,
                      error='Emergency stop; release it and open a fresh browser before continuing', updated_at=datetime('now')
                     WHERE status NOT IN ('closed','needsAttention')")
            .execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(changed == 1)
}

pub async fn held_tasks(pool: &SqlitePool) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar(
        "SELECT task_id FROM computer_use_browser_sessions WHERE status='needsAttention'",
    )
    .fetch_all(pool)
    .await?)
}

pub async fn release(pool: &SqlitePool, expected: i32) -> Result<bool> {
    Ok(sqlx::query(
        "UPDATE executor_control SET stopped=0,generation=generation+1 WHERE id=1 AND stopped=1 AND generation=?",
    )
    .bind(expected)
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}
