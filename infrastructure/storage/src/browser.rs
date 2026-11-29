//! Browser session rows and takeover holds. A hold outlives a dead Runtime and is kept until a
//! fresh browser has been opened and observed; nothing here grants a lease or changes authority.
use anyhow::Result;
use sqlx::{FromRow, SqlitePool};

#[derive(Clone, FromRow)]
pub struct Row {
    pub id: String,
    pub task_id: String,
    pub generation: i32,
    pub status: String,
    pub origins_json: String,
    pub url: String,
    pub title: String,
    pub observed_at: Option<String>,
    pub error: Option<String>,
    pub profile_id: Option<String>,
    pub provider: String,
}

#[derive(Clone, FromRow)]
pub struct Hold {
    pub url: String,
}

pub async fn get(pool: &SqlitePool, task: &str) -> Result<Option<Row>> {
    Ok(
        sqlx::query_as("SELECT * FROM browser_sessions WHERE task_id=?")
            .bind(task)
            .fetch_optional(pool)
            .await?,
    )
}

pub async fn list(pool: &SqlitePool, owner: &str) -> Result<Vec<Row>> {
    Ok(sqlx::query_as("SELECT * FROM browser_sessions WHERE owner_session_id=? ORDER BY updated_at DESC LIMIT 100")
        .bind(owner).fetch_all(pool).await?)
}

pub async fn insert(
    pool: &SqlitePool,
    task: &str,
    owner: &str,
    url: &str,
    profile_id: Option<&str>,
    provider: &str,
    origins_json: &str,
) -> Result<Row> {
    sqlx::query("INSERT INTO browser_sessions(id,task_id,owner_session_id,status,origins_json,url,profile_id,provider) VALUES(lower(hex(randomblob(16))),?,?,'starting',?,?,?,?) ON CONFLICT(task_id) DO UPDATE SET id=lower(hex(randomblob(16))),generation=generation+1,status='starting',origins_json=excluded.origins_json,url=excluded.url,profile_id=excluded.profile_id,provider=excluded.provider,title='',observed_at=NULL,error=NULL,updated_at=datetime('now') WHERE browser_sessions.status IN ('closed','needsAttention','starting')")
        .bind(task).bind(owner).bind(origins_json).bind(url).bind(profile_id).bind(provider)
        .execute(pool).await?;
    Ok(get(pool, task)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Browser session missing"))?)
}

pub async fn update(pool: &SqlitePool, row: &Row, expected: i32) -> Result<bool> {
    Ok(sqlx::query("UPDATE browser_sessions SET generation=?,status=?,url=?,title=?,observed_at=?,error=?,updated_at=datetime('now')
        WHERE task_id=? AND id=? AND generation=? AND status NOT IN ('closed','needsAttention')")
        .bind(row.generation).bind(&row.status).bind(&row.url).bind(&row.title)
        .bind(&row.observed_at).bind(&row.error).bind(&row.task_id).bind(&row.id).bind(expected)
        .execute(pool).await?.rows_affected() == 1)
}

pub async fn owner_of(pool: &SqlitePool, task: &str, session: &str) -> Result<Option<String>> {
    Ok(
        sqlx::query_scalar(
            "SELECT owner_session_id FROM browser_sessions WHERE task_id=? AND id=?",
        )
        .bind(task)
        .bind(session)
        .fetch_optional(pool)
        .await?,
    )
}

pub async fn hold_get(pool: &SqlitePool, task: &str) -> Result<Option<Hold>> {
    Ok(
        sqlx::query_as("SELECT url FROM browser_holds WHERE task_id=?")
            .bind(task)
            .fetch_optional(pool)
            .await?,
    )
}

pub async fn hold_clear(
    pool: &SqlitePool,
    task: &str,
    session: &str,
    generation: i32,
) -> Result<bool> {
    Ok(sqlx::query(
        "DELETE FROM browser_holds WHERE task_id=? AND EXISTS (
        SELECT 1 FROM browser_sessions WHERE id=? AND task_id=browser_holds.task_id
        AND generation=? AND status='agent' AND observed_at IS NOT NULL)",
    )
    .bind(task)
    .bind(session)
    .bind(generation)
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

pub async fn hold_capture(pool: &SqlitePool) -> Result<Vec<String>> {
    sqlx::query("INSERT INTO browser_holds(task_id,url,title,origins_json) SELECT task_id,url,title,origins_json FROM browser_sessions WHERE status='human' ON CONFLICT(task_id) DO UPDATE SET url=excluded.url,title=excluded.title,origins_json=excluded.origins_json")
        .execute(pool).await?;
    Ok(sqlx::query_scalar("SELECT task_id FROM browser_holds")
        .fetch_all(pool)
        .await?)
}
