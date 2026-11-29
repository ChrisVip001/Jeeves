//! Owner revisions are bound to the admitted Run, independent of its current driver.
use anyhow::{Result, ensure};
use sqlx::SqlitePool;
use std::sync::Arc;

pub async fn record(
    pool: &SqlitePool,
    task: &str,
    run: &str,
    message: &str,
    instruction: &str,
) -> Result<bool> {
    ensure!(
        !instruction.trim().is_empty() && !message.trim().is_empty(),
        "A revision needs an instruction and a message ID"
    );
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    if let Some((existing, text)) = sqlx::query_as::<_, (Option<String>, String)>(
        "SELECT run_id,instruction FROM task_amendments WHERE task_id=? AND message_id=?",
    )
    .bind(task)
    .bind(message)
    .fetch_optional(&mut *tx)
    .await?
    {
        ensure!(
            existing.as_deref() == Some(run) && text == instruction,
            "Revision ID already used for different input"
        );
        return Ok(false);
    }
    let changed = sqlx::query(
        "INSERT INTO task_amendments(task_id,run_id,message_id,instruction)
         SELECT t.id,r.id,?,? FROM agent_tasks t JOIN task_runs r ON r.task_id=t.id
         WHERE t.id=? AND r.id=? AND r.executor='react' AND r.status='running' AND t.status='running'
           AND t.current_turn_id=coalesce(r.turn_id,r.id)",
    ).bind(message).bind(instruction).bind(task).bind(run).execute(&mut *tx).await?.rows_affected();
    ensure!(
        changed == 1,
        "The specified Run is no longer executing this task"
    );
    tx.commit().await?;
    Ok(true)
}

pub async fn list(pool: &SqlitePool, run: &str) -> Result<Vec<String>> {
    Ok(
        sqlx::query_scalar("SELECT instruction FROM task_amendments WHERE run_id=? ORDER BY rowid")
            .bind(run)
            .fetch_all(pool)
            .await?,
    )
}

pub(crate) fn reader(pool: SqlitePool, run: String) -> crate::agent_loop::RevisionReader {
    Arc::new(move || {
        let pool = pool.clone();
        let run = run.clone();
        Box::pin(async move { list(&pool, &run).await })
    })
}
