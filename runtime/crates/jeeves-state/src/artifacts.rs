//! Run-scoped artifact deliverables keyed by `(run_id, path)`.

use anyhow::Result;
use sqlx::{FromRow, SqlitePool};

/// One delivered file produced by a task run.
#[derive(Debug, Clone, FromRow)]
pub struct ArtifactRow {
    pub id: i64,
    pub task_id: String,
    pub run_id: Option<String>,
    /// Absolute or task-relative path as written.
    pub path: String,
    pub bytes: i64,
    pub written_text: Option<String>,
    pub at: String,
}

/// The artifact store. Clone is cheap (one pool handle).
#[derive(Clone)]
pub struct Artifacts {
    pool: SqlitePool,
}

impl Artifacts {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    /// Record (or refresh) one delivered file for a run.
    pub async fn add(
        &self,
        task_id: &str,
        run_id: Option<&str>,
        path: &str,
        bytes: i64,
    ) -> Result<()> {
        self.add_with_text(task_id, run_id, path, bytes, None).await
    }

    pub async fn add_with_text(
        &self,
        task_id: &str,
        run_id: Option<&str>,
        path: &str,
        bytes: i64,
        text: Option<&str>,
    ) -> Result<()> {
        let run_key = run_id.unwrap_or("");
        sqlx::query(
            "INSERT INTO task_artifacts (task_id, run_id, path, bytes, written_text) VALUES (?, ?, ?, ?, ?)
             ON CONFLICT(run_id, path) DO UPDATE SET
                 task_id = excluded.task_id,
                 bytes = excluded.bytes,
                 written_text = excluded.written_text,
                 at = datetime('now')",
        )
        .bind(task_id)
        .bind(run_key)
        .bind(path)
        .bind(bytes.max(0))
        .bind(text)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Newest first across the task's runs.
    pub async fn list(&self, task_id: &str, limit: i64) -> Result<Vec<ArtifactRow>> {
        Ok(sqlx::query_as::<_, ArtifactRow>(
            "SELECT id, task_id, NULLIF(run_id, '') AS run_id, path, bytes, written_text, at
             FROM task_artifacts
             WHERE task_id = ?
             ORDER BY id DESC
             LIMIT ?",
        )
        .bind(task_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?)
    }

    /// Artifacts recorded specifically for one execution run of a task, newest first.
    pub async fn list_for_run(
        &self,
        task_id: &str,
        run_id: &str,
        limit: i64,
    ) -> Result<Vec<ArtifactRow>> {
        Ok(sqlx::query_as::<_, ArtifactRow>(
            "SELECT id, task_id, NULLIF(run_id, '') AS run_id, path, bytes, written_text, at
             FROM task_artifacts
             WHERE task_id = ? AND run_id = ?
             ORDER BY id DESC
             LIMIT ?",
        )
        .bind(task_id)
        .bind(run_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?)
    }
}
