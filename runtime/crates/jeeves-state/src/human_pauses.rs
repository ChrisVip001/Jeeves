//! Human continuation is the only path that clears a durable pause fence.
use anyhow::Result;
use sqlx::SqlitePool;

#[derive(Clone)]
pub struct HumanPauses {
    pool: SqlitePool,
}
impl HumanPauses {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }
    pub async fn is_paused(&self, task_id: &str) -> Result<bool> {
        Ok(
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM task_pause_fences WHERE task_id=?)")
                .bind(task_id)
                .fetch_one(&self.pool)
                .await?,
        )
    }
    /// Commit human authorization, task activation and its recovery boundary together.
    pub async fn resume_checkpoint(
        &self,
        task_id: &str,
        turn_id: &str,
        expected_messages: &str,
        messages_json: &str,
    ) -> Result<()> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let run: String = sqlx::query_scalar(
            "SELECT run_id FROM turn_checkpoints WHERE turn_id=? AND messages_json=?",
        )
        .bind(turn_id)
        .bind(expected_messages)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Checkpoint changed before human continuation"))?;
        crate::operations::require_settled(&mut tx, &run).await?;
        let changed = sqlx::query("UPDATE agent_tasks SET status='running',current_turn_id=?,suspend_reason=NULL,updated_at=datetime('now') WHERE id=? AND status IN ('suspended','needs_attention')")
            .bind(turn_id).bind(task_id).execute(&mut *tx).await?.rows_affected();
        anyhow::ensure!(changed == 1, "Task changed before human continuation");
        let changed = sqlx::query("UPDATE turn_checkpoints SET status='open',messages_json=?,updated_at=datetime('now') WHERE turn_id=? AND status IN ('open','suspended','waiting_jobs','waiting_input','done','abandoned') AND run_id=(SELECT id FROM task_runs WHERE task_id=? ORDER BY started_at DESC,rowid DESC LIMIT 1)")
            .bind(messages_json).bind(turn_id).bind(task_id).execute(&mut *tx).await?.rows_affected();
        anyhow::ensure!(changed == 1, "Checkpoint changed before human continuation");
        sqlx::query("DELETE FROM run_model_routes WHERE binding IS NULL AND run_id=(SELECT run_id FROM turn_checkpoints WHERE turn_id=?)")
            .bind(turn_id).execute(&mut *tx).await?;
        sqlx::query(
            "UPDATE model_requests SET retry_authorized_at=COALESCE(retry_authorized_at,datetime('now'))
             WHERE task_id=? AND turn_id=? AND termination='interrupted' AND run_id=(
                 SELECT run_id FROM turn_checkpoints WHERE turn_id=? AND start_input_json IS NOT NULL)"
        ).bind(task_id).bind(turn_id).bind(turn_id).execute(&mut *tx).await?;
        sqlx::query("UPDATE model_attempts SET reviewed_at=datetime('now') WHERE reviewed_at IS NULL AND input_tokens IS NULL
            AND request_id IN (SELECT id FROM model_requests WHERE task_id=? AND termination!='in_flight')")
            .bind(task_id).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM task_pause_fences WHERE task_id=?")
            .bind(task_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
    /// Host-only human authorization; a model must never receive this operation as a tool.
    pub async fn authorize_resume(&self, task_id: &str) -> Result<()> {
        sqlx::query("DELETE FROM task_pause_fences WHERE task_id=?")
            .bind(task_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}
