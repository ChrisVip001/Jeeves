//! Standalone document checkpoints in the scope database.
use anyhow::{Context, Result, ensure};
use jeeves_kernel::workflow::{Assignment, Journal, Run};
use sqlx::SqlitePool;
use std::path::Path;

pub struct Runs(SqlitePool);

impl Runs {
    pub async fn open(dir: &Path, create: bool) -> Result<Self> {
        let path = dir.join("state.db");
        ensure!(create || path.is_file(), "Unknown Engine scope");
        let db = crate::open(&path).await?;
        Ok(Self(db))
    }

    pub async fn admit(&self, assignment: Assignment) -> Result<Run> {
        let execution_id = sqlx::query_scalar("SELECT lower(hex(randomblob(16)))")
            .fetch_one(&self.0)
            .await?;
        let run = Run::new(execution_id, assignment)?;
        sqlx::query(
            "INSERT INTO document_checkpoints VALUES (?, 0, 1, ?) ON CONFLICT(id) DO NOTHING",
        )
        .bind(&run.assignment.id)
        .bind(serde_json::to_string(&run)?)
        .execute(&self.0)
        .await?;
        let stored = self.load(&run.assignment.id).await?;
        ensure!(
            stored.assignment == run.assignment,
            "run ID already binds a different assignment"
        );
        Ok(stored)
    }

    pub async fn load(&self, id: &str) -> Result<Run> {
        let (version, revision, json): (i64, i64, String) = sqlx::query_as(
            "SELECT version, revision, checkpoint FROM document_checkpoints WHERE id=?",
        )
        .bind(id)
        .fetch_one(&self.0)
        .await
        .context("loading Engine run")?;
        ensure!(version == 1, "unsupported checkpoint version {version}");
        let run: Run = serde_json::from_str(&json)?;
        ensure!(
            revision == run.revision && run.assignment.id == id,
            "checkpoint identity mismatch"
        );
        Ok(run)
    }
}

impl Journal for Runs {
    async fn save(&self, run: &Run, previous: i64) -> Result<()> {
        let written = sqlx::query(
            "UPDATE document_checkpoints SET revision=?, checkpoint=? WHERE id=? AND version=1 AND revision=?",
        )
        .bind(run.revision)
        .bind(serde_json::to_string(run)?)
        .bind(&run.assignment.id)
        .bind(previous)
        .execute(&self.0)
        .await?;
        ensure!(written.rows_affected() == 1, "stale Engine revision");
        Ok(())
    }
}
