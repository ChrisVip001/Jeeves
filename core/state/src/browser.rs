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
        sqlx::query_as("SELECT * FROM computer_use_browser_sessions WHERE task_id=?")
            .bind(task)
            .fetch_optional(pool)
            .await?,
    )
}

pub async fn list(pool: &SqlitePool, owner: &str) -> Result<Vec<Row>> {
    Ok(sqlx::query_as("SELECT * FROM computer_use_browser_sessions WHERE owner_session_id=? ORDER BY updated_at DESC LIMIT 100")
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
    sqlx::query("INSERT INTO computer_use_browser_sessions(id,task_id,owner_session_id,status,origins_json,url,profile_id,provider) VALUES(lower(hex(randomblob(16))),?,?,'starting',?,?,?,?) ON CONFLICT(task_id) DO UPDATE SET id=lower(hex(randomblob(16))),generation=generation+1,status='starting',origins_json=excluded.origins_json,url=excluded.url,profile_id=excluded.profile_id,provider=excluded.provider,title='',observed_at=NULL,error=NULL,updated_at=datetime('now') WHERE computer_use_browser_sessions.status IN ('closed','needsAttention','starting')")
        .bind(task).bind(owner).bind(origins_json).bind(url).bind(profile_id).bind(provider)
        .execute(pool).await?;
    get(pool, task)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Browser session missing"))
}

pub async fn update(pool: &SqlitePool, row: &Row, expected: i32) -> Result<bool> {
    Ok(sqlx::query("UPDATE computer_use_browser_sessions SET generation=?,status=?,url=?,title=?,observed_at=?,error=?,updated_at=datetime('now')
        WHERE task_id=? AND id=? AND generation=? AND status NOT IN ('closed','needsAttention')")
        .bind(row.generation).bind(&row.status).bind(&row.url).bind(&row.title)
        .bind(&row.observed_at).bind(&row.error).bind(&row.task_id).bind(&row.id).bind(expected)
        .execute(pool).await?.rows_affected() == 1)
}

pub async fn owner_of(pool: &SqlitePool, task: &str, session: &str) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "SELECT owner_session_id FROM computer_use_browser_sessions WHERE task_id=? AND id=?",
    )
    .bind(task)
    .bind(session)
    .fetch_optional(pool)
    .await?)
}

pub async fn hold_get(pool: &SqlitePool, task: &str) -> Result<Option<Hold>> {
    Ok(
        sqlx::query_as("SELECT url FROM computer_use_browser_holds WHERE task_id=?")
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
        "DELETE FROM computer_use_browser_holds WHERE task_id=? AND EXISTS (
        SELECT 1 FROM computer_use_browser_sessions WHERE id=? AND task_id=computer_use_browser_holds.task_id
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
    sqlx::query("INSERT INTO computer_use_browser_holds(task_id,url,title,origins_json) SELECT task_id,url,title,origins_json FROM computer_use_browser_sessions WHERE status='human' ON CONFLICT(task_id) DO UPDATE SET url=excluded.url,title=excluded.title,origins_json=excluded.origins_json")
        .execute(pool).await?;
    Ok(
        sqlx::query_scalar("SELECT task_id FROM computer_use_browser_holds")
            .fetch_all(pool)
            .await?,
    )
}

pub async fn owner_by_id(pool: &SqlitePool, id: &str) -> Result<String> {
    Ok(
        sqlx::query_scalar("SELECT owner_session_id FROM computer_use_browser_sessions WHERE id=?")
            .bind(id)
            .fetch_one(pool)
            .await?,
    )
}

pub async fn begin_pause(
    pool: &SqlitePool,
    task: &str,
    id: &str,
    generation: i32,
    next: i32,
) -> Result<bool> {
    Ok(sqlx::query("UPDATE computer_use_browser_sessions SET generation=?,status='pausing' WHERE task_id=? AND id=? AND generation=?")
        .bind(next).bind(task).bind(id).bind(generation)
        .execute(pool).await?.rows_affected() == 1)
}

pub async fn set_origins(
    pool: &SqlitePool,
    id: &str,
    generation: i32,
    origins_json: &str,
) -> Result<bool> {
    Ok(sqlx::query(
        "UPDATE computer_use_browser_sessions SET origins_json=? WHERE id=? AND generation=? AND status='human'",
    )
    .bind(origins_json)
    .bind(id)
    .bind(generation)
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

pub async fn mark_held(pool: &SqlitePool, task: &str, message: &str) -> Result<()> {
    sqlx::query("UPDATE computer_use_browser_sessions SET status='needsAttention',generation=generation+1,error=?,updated_at=datetime('now') WHERE task_id=? AND status NOT IN ('closed','needsAttention')")
        .bind(message).bind(task).execute(pool).await?;
    Ok(())
}

pub async fn mark_all_ended(pool: &SqlitePool, message: &str) -> Result<()> {
    sqlx::query("UPDATE computer_use_browser_sessions SET status='needsAttention',generation=generation+1,error=?,updated_at=datetime('now') WHERE status NOT IN ('closed','needsAttention')")
        .bind(message).execute(pool).await?;
    Ok(())
}

pub async fn mark_failed(pool: &SqlitePool, id: &str, reason: &str) -> Result<()> {
    sqlx::query("UPDATE computer_use_browser_sessions SET generation=generation+1,status='needsAttention',error=?,observed_at=NULL,
        updated_at=datetime('now') WHERE id=? AND status NOT IN ('closed','needsAttention')")
        .bind(reason).bind(id).execute(pool).await?;
    Ok(())
}

#[derive(Clone, FromRow)]
pub struct Download {
    pub session_id: String,
    pub download_id: String,
    pub task_id: String,
    pub name: String,
    pub body: Vec<u8>,
}

pub async fn clear_download_body(pool: &SqlitePool, session: &str, id: &str) -> Result<()> {
    sqlx::query(
        "UPDATE computer_use_browser_downloads SET body=NULL WHERE session_id=? AND download_id=?",
    )
    .bind(session)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn pending_downloads(pool: &SqlitePool) -> Result<Vec<(String, String)>> {
    Ok(sqlx::query_as(
        "SELECT session_id,download_id FROM computer_use_browser_downloads WHERE body IS NOT NULL",
    )
    .fetch_all(pool)
    .await?)
}

pub async fn pending_download(
    pool: &SqlitePool,
    session: &str,
    id: &str,
) -> Result<Option<Download>> {
    Ok(sqlx::query_as(
        "SELECT * FROM computer_use_browser_downloads WHERE session_id=? AND download_id=? AND body IS NOT NULL",
    )
    .bind(session)
    .bind(id)
    .fetch_optional(pool)
    .await?)
}

pub async fn saved_downloads(pool: &SqlitePool, session: &str) -> Result<Vec<(String, bool)>> {
    Ok(sqlx::query_as(
        "SELECT download_id,body IS NULL FROM computer_use_browser_downloads WHERE session_id=?",
    )
    .bind(session)
    .fetch_all(pool)
    .await?)
}

pub async fn download_exists(pool: &SqlitePool, session: &str, id: &str) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM computer_use_browser_downloads WHERE session_id=? AND download_id=?)",
    )
    .bind(session)
    .bind(id)
    .fetch_one(pool)
    .await?)
}

pub async fn insert_download(
    pool: &SqlitePool,
    id: &str,
    name: &str,
    body: &[u8],
    session: &str,
    task: &str,
    generation: i32,
) -> Result<bool> {
    Ok(sqlx::query("INSERT INTO computer_use_browser_downloads(session_id,download_id,task_id,name,body)
        SELECT id,?,task_id,?,? FROM computer_use_browser_sessions WHERE id=? AND task_id=? AND generation=? AND status='human'")
        .bind(id).bind(name).bind(body).bind(session).bind(task).bind(generation)
        .execute(pool).await?.rows_affected() == 1)
}

pub async fn exists_for_task(pool: &SqlitePool, task: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM computer_use_browser_sessions WHERE task_id=?)")
        .bind(task)
        .fetch_one(pool)
        .await
}
