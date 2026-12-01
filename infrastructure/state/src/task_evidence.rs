//! The evidence grants and source bindings a task was admitted with (`agent_tasks`), and the
//! operation observations they are checked against.
use sqlx::{SqliteConnection, SqlitePool};

/// Whether the task's saved binding is a public-research binding.
pub async fn uses_public(pool: &SqlitePool, task: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT CASE WHEN json_valid(evidence_bindings) THEN json_type(evidence_bindings,'$.public_research') IS NOT NULL ELSE 0 END FROM agent_tasks WHERE id=?")
        .bind(task)
        .fetch_one(pool)
        .await
}

/// Store the grants and the binding computed from them, in the caller's transaction.
pub async fn save_on(
    conn: &mut SqliteConnection,
    task: &str,
    bindings_json: &str,
    reads_json: &str,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE agent_tasks SET evidence_bindings=?,evidence_reads=? WHERE id=?")
        .bind(bindings_json)
        .bind(reads_json)
        .bind(task)
        .execute(conn)
        .await?;
    Ok(())
}

/// What a run's task stored at admission.
pub struct StoredScope {
    pub turn: String,
    pub task: String,
    pub reads: Option<String>,
    pub bindings: Option<String>,
    /// The task predates stored grants but already collected research evidence.
    pub legacy: bool,
}

pub async fn stored_scope(pool: &SqlitePool, run: &str) -> sqlx::Result<StoredScope> {
    let (turn, task, reads, bindings, legacy): (String, String, Option<String>, Option<String>, bool) =
        sqlx::query_as(
            "SELECT coalesce(r.turn_id,r.id),t.id,t.evidence_reads,t.evidence_bindings,
         (EXISTS(SELECT 1 FROM research_evidence e WHERE e.task_id=t.id) OR EXISTS(SELECT 1 FROM json_each(t.acceptance_json) WHERE json_extract(value,'$.kind')='researchEvidence'))
         FROM agent_tasks t JOIN task_runs r ON r.task_id=t.id WHERE r.id=?",
        )
        .bind(run)
        .fetch_one(pool)
        .await?;
    Ok(StoredScope {
        turn,
        task,
        reads,
        bindings,
        legacy,
    })
}

/// A page was fetched and settled during this run.
pub async fn fetched_page(pool: &SqlitePool, run: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM tool_operations
                    WHERE run_id=? AND tool='fetch_url' AND status='succeeded')",
    )
    .bind(run)
    .fetch_one(pool)
    .await
}

/// (grants, bindings) exactly as stored for a task.
pub async fn grants_and_bindings(
    pool: &SqlitePool,
    task: &str,
) -> sqlx::Result<(Option<String>, Option<String>)> {
    sqlx::query_as("SELECT evidence_reads,evidence_bindings FROM agent_tasks WHERE id=?")
        .bind(task)
        .fetch_one(pool)
        .await
}

/// Digests of every page text `fetch_url` returned to this task, across all of its runs.
pub async fn fetched_page_digests(pool: &SqlitePool, task: &str) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar(
        "SELECT DISTINCT output_digest FROM tool_operations WHERE task_id=? AND tool='fetch_url' AND status='succeeded' AND output_digest IS NOT NULL",
    )
    .bind(task)
    .fetch_all(pool)
    .await
}

/// (tool, input digest) of every read that succeeded with a recorded output in this run.
pub async fn observed_reads(pool: &SqlitePool, run: &str) -> sqlx::Result<Vec<(String, String)>> {
    sqlx::query_as(
        "SELECT DISTINCT tool,input_digest FROM tool_operations WHERE run_id=? AND status='succeeded' AND output_preview IS NOT NULL AND output_digest IS NOT NULL",
    )
    .bind(run)
    .fetch_all(pool)
    .await
}
