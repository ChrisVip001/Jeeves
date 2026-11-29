//! Independent records of what a delivery showed at the time it was accepted.
use anyhow::Result;
use sqlx::SqlitePool;

pub async fn store(pool: &SqlitePool, task: &str, run: &str, json: &str) -> Result<()> {
    sqlx::query("INSERT INTO task_reviews(task_id,run_id,review_json) VALUES(?,?,?) ON CONFLICT(task_id,run_id) DO NOTHING")
        .bind(task).bind(run).bind(json).execute(pool).await?;
    Ok(())
}

pub async fn load(pool: &SqlitePool, task: &str, run: &str) -> Result<Option<String>> {
    Ok(
        sqlx::query_scalar("SELECT review_json FROM task_reviews WHERE task_id=? AND run_id=?")
            .bind(task)
            .bind(run)
            .fetch_optional(pool)
            .await?,
    )
}

pub async fn remember_base(pool: &SqlitePool, task: &str, base: &str) -> Result<()> {
    sqlx::query("INSERT INTO task_review_bases(task_id,base_commit) VALUES(?,?)")
        .bind(task)
        .bind(base)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn base(pool: &SqlitePool, task: &str) -> Result<Option<String>> {
    Ok(
        sqlx::query_scalar("SELECT base_commit FROM task_review_bases WHERE task_id=?")
            .bind(task)
            .fetch_optional(pool)
            .await?,
    )
}
