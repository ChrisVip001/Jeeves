//! Legacy schedule skips and the frozen cron occurrences that outlive a process restart.
use anyhow::Result;
use sqlx::{SqliteConnection, SqlitePool};

/// Whether the cron worker that owns `run_id` lost its lease or left the executing phase.
pub async fn cron_worker_expired(
    conn: &mut SqliteConnection,
    run_id: Option<&str>,
) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM trigger_executions WHERE wake_key=? AND kind='cron' AND (phase!='executing' OR lease_until<=unixepoch()))",
    )
    .bind(run_id)
    .fetch_one(conn)
    .await?)
}

/// Keep the reply of a finished cron task so a replayed occurrence can return it.
pub async fn record_cron_reply(
    conn: &mut SqliteConnection,
    run_id: Option<&str>,
    reply: &str,
) -> Result<()> {
    sqlx::query(
        "UPDATE trigger_executions SET completed_reply=? WHERE wake_key=? AND kind='cron' AND phase='executing' AND completed_reply IS NULL",
    )
    .bind(reply)
    .bind(run_id)
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn skip(pool: &SqlitePool, name: &str, minute: &str, reason: &str) -> Result<()> {
    sqlx::query(
        "INSERT INTO personal_ops_schedule_skips(name,minute,reason) VALUES(?,?,?) ON CONFLICT DO NOTHING",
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
        "INSERT OR IGNORE INTO personal_ops_schedule_skips(name,minute,reason)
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
        "INSERT OR IGNORE INTO personal_ops_schedule_skips(name,minute,reason) VALUES(?,replace(?,' ','T'),?)",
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
        WHEN claimed_minute IS NOT NULL AND claimed_minute<>? THEN 'Previous occurrence still owns this schedule: '||claimed_minute ELSE 'One-shot declaration changed or no longer exists' END FROM personal_ops_schedule_state WHERE name=?")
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

pub async fn action_input(pool: &SqlitePool, key: &str) -> Result<String> {
    Ok(sqlx::query_scalar(
        "SELECT input FROM trigger_executions WHERE wake_key=? AND kind='action'",
    )
    .bind(key)
    .fetch_one(pool)
    .await?)
}

pub async fn started_ms(pool: &SqlitePool, key: &str) -> Result<i64> {
    Ok(
        sqlx::query_scalar("SELECT started_ms FROM trigger_executions WHERE wake_key=?")
            .bind(key)
            .fetch_one(pool)
            .await?,
    )
}

pub async fn started_ms_on(conn: &mut SqliteConnection, key: &str) -> Result<i64> {
    Ok(
        sqlx::query_scalar("SELECT started_ms FROM trigger_executions WHERE wake_key=?")
            .bind(key)
            .fetch_one(conn)
            .await?,
    )
}

pub async fn delivery_authorized(conn: &mut SqliteConnection, key: &str, end: i64) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM personal_ops_responsibility_runs a JOIN wake_inbox w ON w.source_key=a.wake_key JOIN personal_ops_responsibilities r ON r.id=a.responsibility_id WHERE a.wake_key=? AND a.status='preparing' AND w.state='pending' AND r.status='active' AND r.revision=w.responsibility_revision AND ?>unixepoch('subsec')*1000)")
        .bind(key).bind(end).fetch_one(conn).await?)
}

pub async fn set_outcome(conn: &mut SqliteConnection, key: &str, outcome: &str) -> Result<()> {
    sqlx::query("UPDATE personal_ops_responsibility_runs SET outcome=? WHERE wake_key=? AND status='preparing'")
        .bind(outcome)
        .bind(key)
        .execute(conn)
        .await?;
    Ok(())
}

pub async fn save_periodic_checkpoint(
    conn: &mut SqliteConnection,
    key: &str,
    revision: i64,
    json: &str,
    previous: i64,
    requires_authority: bool,
) -> Result<bool> {
    Ok(sqlx::query(
        "UPDATE personal_ops_periodic_runs SET revision=?,checkpoint=? WHERE wake_key=? AND revision=?
             AND (NOT ? OR EXISTS(SELECT 1 FROM authorized_periodic_runs WHERE wake_key=?))",
    )
    .bind(revision)
    .bind(json)
    .bind(key)
    .bind(previous)
    .bind(requires_authority)
    .bind(key)
    .execute(conn)
    .await?
    .rows_affected()
        == 1)
}

pub async fn set_run_body(conn: &mut SqliteConnection, key: &str, body: &str) -> Result<()> {
    sqlx::query("UPDATE personal_ops_responsibility_runs SET body=? WHERE wake_key=?")
        .bind(body)
        .bind(key)
        .execute(conn)
        .await?;
    Ok(())
}

pub async fn unfinished(pool: &SqlitePool) -> Result<Option<String>> {
    Ok(sqlx::query_scalar("SELECT p.wake_key FROM personal_ops_periodic_runs p
        JOIN personal_ops_responsibility_runs r USING(wake_key) WHERE r.status='preparing' ORDER BY p.rowid LIMIT 1")
        .fetch_optional(pool).await?)
}

pub async fn is_preparing(pool: &SqlitePool, key: &str) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM personal_ops_responsibility_runs WHERE wake_key=? AND status='preparing')",
    )
    .bind(key)
    .fetch_one(pool)
    .await?)
}

#[derive(Clone, sqlx::FromRow)]
pub struct PeriodicRow {
    pub input: String,
    pub generate_report: bool,
    pub revision: i64,
    pub checkpoint: Option<String>,
    pub deadline_ms: i64,
    pub delivery_kind: String,
    pub recipient: Option<String>,
}

pub async fn periodic_row(pool: &SqlitePool, key: &str) -> Result<PeriodicRow> {
    Ok(sqlx::query_as("SELECT input,generate_report,revision,checkpoint,deadline_ms,delivery_kind,recipient FROM personal_ops_periodic_runs WHERE wake_key=?")
        .bind(key).fetch_one(pool).await?)
}

pub async fn uncertain_delivery(
    conn: &mut SqliteConnection,
    key: &str,
) -> Result<Option<(String, i32, bool, Option<String>)>> {
    sqlx::query_as("SELECT a.responsibility_id,w.responsibility_revision,p.send_started,p.message_id FROM personal_ops_periodic_runs p
         JOIN personal_ops_responsibility_runs a USING(wake_key) JOIN wake_inbox w ON w.source_key=p.wake_key
         WHERE p.wake_key=? AND (p.send_started=1 OR json_extract(p.checkpoint,'$.phase')='ModelPending')")
        .bind(key).fetch_optional(conn).await
        .map_err(Into::into)
}

pub async fn keep_body(conn: &mut SqliteConnection, key: &str, body: Option<&str>) -> Result<()> {
    sqlx::query("UPDATE personal_ops_responsibility_runs SET body=coalesce(body,?) WHERE wake_key=? AND status='preparing'")
        .bind(body).bind(key).execute(conn).await?;
    Ok(())
}

pub async fn feishu_authorized(pool: &SqlitePool, key: &str) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM authorized_periodic_runs auth
         JOIN personal_ops_responsibility_runs a USING(wake_key) JOIN personal_ops_responsibilities r ON r.id=a.responsibility_id
         WHERE auth.wake_key=? AND coalesce(json_extract(r.budget_json,'$.tools'),a.tools_used+1)>a.tools_used)")
        .bind(key).fetch_one(pool).await?)
}

pub async fn claim_feishu_send(conn: &mut SqliteConnection, key: &str) -> Result<bool> {
    Ok(sqlx::query(
        "UPDATE personal_ops_periodic_runs SET send_started=1 WHERE wake_key=? AND send_started=0
            AND json_extract(checkpoint,'$.phase')='Dispatched'
            AND json_extract(checkpoint,'$.reviews[#-1].valid_until')>unixepoch()
            AND EXISTS(SELECT 1 FROM authorized_periodic_runs WHERE wake_key=?)",
    )
    .bind(key)
    .bind(key)
    .execute(conn)
    .await?
    .rows_affected()
        == 1)
}

pub async fn bump_tools(conn: &mut SqliteConnection, key: &str) -> Result<()> {
    sqlx::query(
        "UPDATE personal_ops_responsibility_runs SET tools_used=tools_used+1 WHERE wake_key=?",
    )
    .bind(key)
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn record_feishu_message(conn: &mut SqliteConnection, key: &str, id: &str) -> Result<()> {
    sqlx::query("UPDATE personal_ops_periodic_runs SET message_id=? WHERE wake_key=?")
        .bind(id)
        .bind(key)
        .execute(conn)
        .await?;
    Ok(())
}

pub async fn claim_feishu_receipt(
    conn: &mut SqliteConnection,
    key: &str,
    reference: &str,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO receipts(task_id,kind,ref,status) VALUES(?,'feishu_message',?,'claimed')",
    )
    .bind(key)
    .bind(reference)
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn feishu_send_state(pool: &SqlitePool, key: &str) -> Result<(bool, Option<String>)> {
    Ok(sqlx::query_as(
        "SELECT send_started,message_id FROM personal_ops_periodic_runs WHERE wake_key=?",
    )
    .bind(key)
    .fetch_one(pool)
    .await?)
}

pub async fn set_feishu_receipt(
    pool: &SqlitePool,
    key: &str,
    reference: &str,
    status: &str,
) -> Result<()> {
    sqlx::query("UPDATE receipts SET status=?,observed_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE task_id=? AND kind='feishu_message' AND ref=?")
        .bind(status).bind(key).bind(reference).execute(pool).await?;
    Ok(())
}

pub async fn publish_chat(
    conn: &mut SqliteConnection,
    key: &str,
    body: &str,
    session: &str,
) -> Result<i64> {
    Ok(sqlx::query(
        "INSERT INTO chat_log(role,content,session_id,source)
         SELECT 'assistant',?,?,p.wake_key FROM personal_ops_periodic_runs p
         JOIN authorized_periodic_runs USING(wake_key)
         WHERE p.wake_key=? AND delivery_kind='chat' AND chat_message_id IS NULL
         AND json_extract(checkpoint,'$.phase')='Dispatched'
         AND json_extract(checkpoint,'$.reviews[#-1].valid_until')>unixepoch()",
    )
    .bind(body)
    .bind(session)
    .bind(key)
    .execute(conn)
    .await?
    .last_insert_rowid())
}

pub async fn set_chat_message(conn: &mut SqliteConnection, key: &str, id: i64) -> Result<()> {
    sqlx::query("UPDATE personal_ops_periodic_runs SET chat_message_id=? WHERE wake_key=?")
        .bind(id)
        .bind(key)
        .execute(conn)
        .await?;
    Ok(())
}

pub async fn chat_receipt(
    pool: &SqlitePool,
    key: &str,
    session: &str,
    body: &str,
) -> Result<(Option<i64>, bool)> {
    sqlx::query_as(
        "SELECT p.chat_message_id, EXISTS(SELECT 1 FROM chat_log c WHERE c.id=p.chat_message_id
         AND c.role='assistant' AND c.session_id=? AND c.source=p.wake_key AND c.content=?)
         FROM personal_ops_periodic_runs p WHERE p.wake_key=?",
    )
    .bind(session)
    .bind(body)
    .bind(key)
    .fetch_one(pool)
    .await
    .map_err(Into::into)
}

pub async fn report_source(pool: &SqlitePool, key: &str) -> Result<Option<(i64, String, String)>> {
    sqlx::query_as(
        "SELECT w.due_ms,r.budget_json,r.purpose FROM authorized_periodic_runs auth
        JOIN wake_inbox w ON w.source_key=auth.wake_key JOIN personal_ops_responsibility_runs a USING(wake_key)
        JOIN personal_ops_responsibilities r ON r.id=a.responsibility_id WHERE auth.wake_key=?",
    )
    .bind(key)
    .fetch_optional(pool)
    .await
    .map_err(Into::into)
}

pub async fn responsibility_requests(pool: &SqlitePool) -> Result<i64> {
    sqlx::query_scalar(
        "SELECT count(*) FROM model_requests WHERE purpose='responsibility'
         AND created_at >= datetime('now','-24 hours')",
    )
    .fetch_one(pool)
    .await
    .map_err(Into::into)
}

pub async fn is_legacy_clock(pool: &SqlitePool, id: &str) -> Result<bool> {
    sqlx::query_scalar::<_, bool>("SELECT digest_json IS NULL AND plan_json IS NULL AND clock_owner='cron' FROM personal_ops_responsibilities WHERE id=?")
        .bind(id).fetch_one(pool).await.map_err(Into::into)
}
