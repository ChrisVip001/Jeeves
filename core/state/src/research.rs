//! Evidence belongs to one Run. Only explicit research continuation can inherit a previous snapshot.
use sqlx::SqlitePool;

#[derive(Clone)]
pub struct ResearchStore {
    pool: SqlitePool,
    task: String,
    run: String,
}

impl ResearchStore {
    pub fn new(pool: SqlitePool, task: String, run: String) -> Self {
        Self { pool, task, run }
    }

    pub async fn load(&self) -> sqlx::Result<Option<String>> {
        sqlx::query_scalar(
            "SELECT state_json FROM deep_research_run_evidence WHERE run_id=? AND task_id=?",
        )
        .bind(&self.run)
        .bind(&self.task)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn inherited(&self) -> sqlx::Result<Option<String>> {
        let parent: Option<String>=sqlx::query_scalar("SELECT d.research_parent_run FROM task_dispatch d JOIN task_runs r ON r.task_id=d.task_id AND r.turn_id=d.turn_id WHERE r.id=? AND d.task_id=? AND d.research_parent_run IS NOT NULL")
            .bind(&self.run).bind(&self.task).fetch_optional(&self.pool).await?;
        match parent {
            Some(id) => sqlx::query_scalar(
                "SELECT state_json FROM deep_research_run_evidence WHERE run_id=? AND task_id=?",
            )
            .bind(id)
            .bind(&self.task)
            .fetch_one(&self.pool)
            .await
            .map(Some),
            None => Ok(None),
        }
    }

    pub async fn save(&self, state: &str) -> sqlx::Result<()> {
        sqlx::query("INSERT INTO deep_research_run_evidence(run_id,task_id,state_json) VALUES(?,?,?) ON CONFLICT(run_id) DO UPDATE SET state_json=excluded.state_json WHERE task_id=excluded.task_id")
            .bind(&self.run).bind(&self.task).bind(state).execute(&self.pool).await?;
        Ok(())
    }
}

/// Whether a task already carries bound research evidence.
pub async fn has_evidence(pool: &SqlitePool, task: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM research_evidence WHERE task_id=?)")
        .bind(task)
        .fetch_one(pool)
        .await
}
