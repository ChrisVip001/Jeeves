//! Legacy schedule skips and the frozen cron occurrences that outlive a process restart.
use anyhow::Result;
use sqlx::{SqliteConnection, SqlitePool};

pub async fn skip(pool: &SqlitePool, name: &str, minute: &str, reason: &str) -> Result<()> {
    sqlx::query(
        "INSERT INTO schedule_skips(name,minute,reason) VALUES(?,?,?) ON CONFLICT DO NOTHING",
    )
    .bind(name)
    .bind(minute)
    .bind(reason)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn skip_missed(
    pool: &SqlitePool,
    name: &str,
    reason: &str,
    minutes_json: &str,
) -> Result<()> {
    sqlx::query(
        "INSERT OR IGNORE INTO schedule_skips(name,minute,reason)
        SELECT ?1,value,?2 FROM json_each(?3) WHERE NOT EXISTS(
        SELECT 1 FROM wake_inbox WHERE source_key='schedule:'||?1||':'||value)",
    )
    .bind(name)
    .bind(reason)
    .bind(minutes_json)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn skip_one_shot(
    conn: &mut SqliteConnection,
    name: &str,
    when: &str,
    reason: &str,
) -> Result<()> {
    sqlx::query(
        "INSERT OR IGNORE INTO schedule_skips(name,minute,reason) VALUES(?,replace(?,' ','T'),?)",
    )
    .bind(name)
    .bind(when)
    .bind(reason)
    .execute(conn)
    .await?;
    Ok(())
}

/// Why an occurrence was refused: duplicate wake, an older claim still holding the schedule, or a
/// changed one-shot declaration. The database decides so the reason survives a restart.
pub async fn admission_reason(
    conn: &mut SqliteConnection,
    key: &str,
    minute: &str,
    name: &str,
) -> Result<String> {
    Ok(sqlx::query_scalar("SELECT CASE WHEN EXISTS(SELECT 1 FROM wake_inbox WHERE source_key=?) OR last_fired_minute=? THEN 'Occurrence already admitted'
        WHEN claimed_minute IS NOT NULL AND claimed_minute<>? THEN 'Previous occurrence still owns this schedule: '||claimed_minute ELSE 'One-shot declaration changed or no longer exists' END FROM schedule_state WHERE name=?")
        .bind(key).bind(minute).bind(minute).bind(name).fetch_one(conn).await?)
}

pub async fn cron_input(pool: &SqlitePool, key: &str) -> Result<String> {
    Ok(
        sqlx::query_scalar("SELECT input FROM trigger_executions WHERE wake_key=? AND kind='cron'")
            .bind(key)
            .fetch_one(pool)
            .await?,
    )
}

pub async fn cron_result(pool: &SqlitePool, key: &str) -> Result<(Option<String>, Option<String>)> {
    Ok(sqlx::query_as("SELECT e.completed_reply,t.last_stop_reason FROM trigger_executions e JOIN agent_tasks t ON t.id=e.wake_key WHERE e.wake_key=?")
        .bind(key).fetch_one(pool).await?)
}
