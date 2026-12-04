//! The preview model a human selected for the Mac window, and fresh frame identifiers.
use anyhow::Result;
use sqlx::SqlitePool;

pub async fn model_profile(pool: &SqlitePool) -> Result<Option<String>> {
    Ok(
        sqlx::query_scalar("SELECT profile_id FROM computer_use_desktop_model WHERE id=1")
            .fetch_one(pool)
            .await?,
    )
}

pub async fn set_model_profile(pool: &SqlitePool, profile: Option<&str>) -> Result<()> {
    sqlx::query("UPDATE computer_use_desktop_model SET profile_id=? WHERE id=1")
        .bind(profile)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn new_frame_id(pool: &SqlitePool) -> Result<String> {
    Ok(sqlx::query_scalar("SELECT lower(hex(randomblob(16)))")
        .fetch_one(pool)
        .await?)
}

pub async fn receipt_insert(pool: &SqlitePool, id: &str, task: &str, action: &str) -> Result<()> {
    sqlx::query("INSERT INTO computer_use_desktop_receipts(id,task_id,status,action) VALUES(?,?,'unknown',?)")
        .bind(id)
        .bind(task)
        .bind(action)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn receipt_set_status(pool: &SqlitePool, id: &str, status: &str) -> Result<()> {
    sqlx::query("UPDATE computer_use_desktop_receipts SET status=? WHERE id=?")
        .bind(status)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn receipts(pool: &SqlitePool, task: &str) -> Result<Vec<(String, String, String)>> {
    Ok(sqlx::query_as("SELECT id,status,action FROM computer_use_desktop_receipts WHERE task_id=? ORDER BY rowid DESC LIMIT 20")
        .bind(task).fetch_all(pool).await?)
}
