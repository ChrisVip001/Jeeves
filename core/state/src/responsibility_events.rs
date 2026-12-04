//! Event positions, cursors and samples. An event identity is never reused with a different
//! fingerprint or cursor; a duplicate only increments a counter.
use sqlx::SqliteConnection;
use sqlx::SqlitePool;

pub async fn latest_sample(
    pool: &SqlitePool,
    source: &str,
    event_type: &str,
    since_ms: i64,
) -> sqlx::Result<Option<(String, Option<String>)>> {
    sqlx::query_as("SELECT fields,event_id FROM personal_ops_responsibility_event_samples WHERE source=? AND event_type=? AND sampled_ms>?")
        .bind(source).bind(event_type).bind(since_ms).fetch_optional(pool).await
}

pub async fn existing_position(
    conn: &mut SqliteConnection,
    source: &str,
    event_type: &str,
    event_id: &str,
) -> sqlx::Result<Option<(String, String)>> {
    sqlx::query_as("SELECT cursor,fingerprint FROM personal_ops_responsibility_event_positions WHERE source=? AND event_type=? AND event_id=?")
        .bind(source).bind(event_type).bind(event_id).fetch_optional(conn).await
}

pub async fn bump_duplicate(
    conn: &mut SqliteConnection,
    source: &str,
    event_type: &str,
    event_id: &str,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE personal_ops_responsibility_event_positions SET duplicates=duplicates+1 WHERE source=? AND event_type=? AND event_id=?")
        .bind(source).bind(event_type).bind(event_id).execute(conn).await?;
    Ok(())
}

pub async fn cursor(
    conn: &mut SqliteConnection,
    source: &str,
    event_type: &str,
) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar(
        "SELECT cursor FROM personal_ops_responsibility_event_cursors WHERE source=? AND event_type=?",
    )
    .bind(source)
    .bind(event_type)
    .fetch_optional(conn)
    .await
}

pub async fn insert_position(
    conn: &mut SqliteConnection,
    source: &str,
    event_type: &str,
    event_id: &str,
    cursor: &str,
    fingerprint: &str,
) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO personal_ops_responsibility_event_positions(source,event_type,event_id,cursor,fingerprint) VALUES(?,?,?,?,?)")
        .bind(source).bind(event_type).bind(event_id).bind(cursor).bind(fingerprint)
        .execute(conn).await?;
    Ok(())
}

pub async fn advance_cursor(
    conn: &mut SqliteConnection,
    source: &str,
    event_type: &str,
    cursor: &str,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO personal_ops_responsibility_event_cursors(source,event_type,cursor) VALUES(?,?,?)
        ON CONFLICT(source,event_type) DO UPDATE SET cursor=excluded.cursor",
    )
    .bind(source)
    .bind(event_type)
    .bind(cursor)
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn sample(
    conn: &mut SqliteConnection,
    source: &str,
    event_type: &str,
    fields: &str,
    sampled_ms: i64,
    event_id: &str,
) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO personal_ops_responsibility_event_samples(source,event_type,fields,sampled_ms,event_id) VALUES(?,?,?,?,?)
         ON CONFLICT(source,event_type) DO UPDATE SET fields=excluded.fields,sampled_ms=excluded.sampled_ms,event_id=excluded.event_id
         WHERE excluded.sampled_ms>=personal_ops_responsibility_event_samples.sampled_ms")
        .bind(source).bind(event_type).bind(fields).bind(sampled_ms).bind(event_id)
        .execute(conn).await?;
    Ok(())
}

pub async fn pending_wakes(conn: &mut SqliteConnection) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT count(*) FROM wake_inbox WHERE state='pending' AND target_task LIKE 'responsibility:%'")
        .fetch_one(conn).await
}

pub async fn subscribers(
    conn: &mut SqliteConnection,
    now_ms: i64,
    source: &str,
    event_type: &str,
) -> sqlx::Result<Vec<(String, i32, i64)>> {
    sqlx::query_as("SELECT id,revision,enabled_ms FROM personal_ops_responsibilities
        WHERE status='active' AND expires_ms>? AND json_extract(plan_json,'$.trigger.kind')='event'
        AND json_extract(plan_json,'$.trigger.source')=? AND json_extract(plan_json,'$.trigger.eventType')=?")
        .bind(now_ms).bind(source).bind(event_type).fetch_all(conn).await
}

pub async fn work_for_key(
    conn: &mut SqliteConnection,
    key: &str,
) -> sqlx::Result<crate::responsibility_runs::Work> {
    sqlx::query_as("SELECT w.source_key AS wake_key,r.id AS responsibility_id,r.plan_json,w.event_json,w.due_ms,r.budget_json,r.expires_ms,w.created_at
         FROM wake_inbox w JOIN personal_ops_responsibilities r ON w.target_task='responsibility:'||r.id WHERE w.source_key=?")
        .bind(key).fetch_one(conn).await
}

pub async fn set_disposition(
    conn: &mut SqliteConnection,
    disposition: &str,
    source: &str,
    event_type: &str,
    event_id: &str,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE personal_ops_responsibility_event_positions SET disposition=? WHERE source=? AND event_type=? AND event_id=?")
        .bind(disposition).bind(source).bind(event_type).bind(event_id).execute(conn).await?;
    Ok(())
}
