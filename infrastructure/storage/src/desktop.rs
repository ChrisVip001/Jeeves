//! The preview model a human selected for the Mac window, and fresh frame identifiers.
use anyhow::Result;
use sqlx::SqlitePool;

pub async fn model_profile(pool: &SqlitePool) -> Result<Option<String>> {
    Ok(
        sqlx::query_scalar("SELECT profile_id FROM desktop_model WHERE id=1")
            .fetch_one(pool)
            .await?,
    )
}

pub async fn set_model_profile(pool: &SqlitePool, profile: Option<&str>) -> Result<()> {
    sqlx::query("UPDATE desktop_model SET profile_id=? WHERE id=1")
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
