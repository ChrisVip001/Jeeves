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
    jeeves_state::amendments::record(pool, task, run, message, instruction).await
}

pub async fn list(pool: &SqlitePool, run: &str) -> Result<Vec<String>> {
    jeeves_state::amendments::list(pool, run).await
}

pub fn reader(pool: SqlitePool, run: String) -> jeeves_loop::RevisionReader {
    Arc::new(move || {
        let pool = pool.clone();
        let run = run.clone();
        Box::pin(async move { list(&pool, &run).await })
    })
}
