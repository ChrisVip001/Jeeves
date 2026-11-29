//! Best-effort channel notices. Claiming and acknowledging are one statement each so a lost
//! process cannot send the same notice twice.
use sqlx::{FromRow, SqlitePool};

#[derive(Clone, FromRow)]
pub struct Notice {
    pub id: String,
    pub chat_id: String,
    pub message_id: String,
    pub status: String,
    pub title: String,
    pub reason: Option<String>,
}

pub async fn claim(pool: &SqlitePool, account: &str) -> sqlx::Result<Option<Notice>> {
    sqlx::query_as("UPDATE channel_notices SET claimed_at=datetime('now') WHERE rowid=(
        SELECT n.rowid FROM channel_notices n JOIN task_sources s ON s.task_id=n.task_id
        WHERE n.account_id=? AND n.claimed_at IS NULL AND s.channel='lark' AND s.account_id=n.account_id
        AND s.chat_id=n.chat_id AND s.message_id=n.message_id ORDER BY n.rowid LIMIT 1)
     RETURNING id,chat_id,message_id,status,title,reason")
        .bind(account).fetch_optional(pool).await
}

pub async fn ack(
    pool: &SqlitePool,
    id: &str,
    account: &str,
    remote_id: &str,
) -> sqlx::Result<bool> {
    Ok(sqlx::query(
        "UPDATE channel_notices SET remote_id=? WHERE id=? AND account_id=?
        AND claimed_at IS NOT NULL AND (remote_id IS NULL OR remote_id=?)",
    )
    .bind(remote_id)
    .bind(id)
    .bind(account)
    .bind(remote_id)
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}
