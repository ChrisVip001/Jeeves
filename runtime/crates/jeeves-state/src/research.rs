//! Bind the durable evidence session to the host-selected task.
use sqlx::SqlitePool;

#[derive(Clone)]
pub struct ResearchStore {
    pool: SqlitePool,
    task: String,
}

impl ResearchStore {
    pub fn new(pool: SqlitePool, task: String) -> Self {
        Self { pool, task }
    }

    pub async fn load(&self) -> sqlx::Result<Option<String>> {
        sqlx::query_scalar("SELECT state_json FROM research_evidence WHERE task_id=?")
            .bind(&self.task)
            .fetch_optional(&self.pool)
            .await
    }

    pub async fn instruction(&self) -> sqlx::Result<Option<String>> {
        sqlx::query_scalar("SELECT instruction FROM conversation_handoffs WHERE task_id=?")
            .bind(&self.task)
            .fetch_optional(&self.pool)
            .await
    }

    pub async fn save(&self, state: &str) -> sqlx::Result<()> {
        sqlx::query("INSERT INTO research_evidence(task_id,state_json) VALUES(?,?) ON CONFLICT(task_id) DO UPDATE SET state_json=excluded.state_json")
            .bind(&self.task).bind(state).execute(&self.pool).await?;
        Ok(())
    }
}
