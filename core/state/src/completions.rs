//! Durable production receipts inserted atomically by task status transitions.
use anyhow::Result;
use sqlx::{FromRow, SqlitePool};

#[derive(Debug, FromRow)]
pub struct CompletionRow {
    pub id: i64,
    pub task_id: String,
    pub session_id: Option<String>,
    pub title: String,
    pub is_goal: bool,
    pub status: String,
    pub reason: String,
    pub notify_target: Option<String>,
}
pub(crate) const RECEIPT_APPROVALS: &str =
    include_str!("../migrations/queries/receipt_approvals.sql");
pub(crate) const RECEIPT_STATUS: &str = include_str!("../migrations/queries/receipt_status.sql");

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceiptApproval {
    pub request_id: String,
    pub tool: String,
    pub outcome: String,
}

#[derive(Debug, FromRow)]
pub struct DeliveryRow {
    #[sqlx(json(nullable))]
    pub approval_decisions: Option<Vec<ReceiptApproval>>,
    pub status: String,
    pub summary: Option<String>,
    pub run_id: Option<String>,
    pub at: String,
}
sqlite_store!(Completions);
impl Completions {
    pub fn schedules(&self) -> crate::schedule_completions::ScheduleCompletions {
        crate::schedule_completions::ScheduleCompletions::new(self.pool.clone())
    }
    pub async fn bind(&self, task_id: &str, requested: bool, target: Option<&str>) -> Result<()> {
        sqlx::query("UPDATE agent_tasks SET completion_notify_requested=?,completion_notify_target=? WHERE id=?")
            .bind(requested).bind(target).bind(task_id).execute(&self.pool).await?;
        Ok(())
    }
    pub async fn latest_delivery(&self, task_id: &str) -> Result<Option<DeliveryRow>> {
        Ok(self.query_deliveries("", task_id, None, 1).await?.pop())
    }
    pub async fn delivery_for_run(
        &self,
        task_id: &str,
        run_id: &str,
    ) -> Result<Option<DeliveryRow>> {
        Ok(self
            .query_deliveries("AND run_id=? ", task_id, Some(run_id), 1)
            .await?
            .pop())
    }
    pub async fn deliveries(&self, task_id: &str, limit: i64) -> Result<Vec<DeliveryRow>> {
        self.query_deliveries("AND run_id IS NOT NULL ", task_id, None, limit)
            .await
    }
    async fn query_deliveries(
        &self,
        extra_where: &str,
        task_id: &str,
        run_id: Option<&str>,
        limit: i64,
    ) -> Result<Vec<DeliveryRow>> {
        let sql = format!(
            "SELECT {RECEIPT_APPROVALS} AS approval_decisions, {RECEIPT_STATUS} AS status,
             summary, run_id, created_at AS at FROM task_completions c
             WHERE task_id=? {extra_where}AND status IN ('done','produced_unverified','failed','cancelled')
             ORDER BY id DESC LIMIT ?"
        );
        let mut query = sqlx::query_as(&sql).bind(task_id);
        if let Some(run_id) = run_id {
            query = query.bind(run_id);
        }
        Ok(query.bind(limit).fetch_all(&self.pool).await?)
    }
    pub async fn pending(&self) -> Result<Vec<CompletionRow>> {
        Ok(sqlx::query_as("SELECT id,task_id,session_id,title,is_goal,status,reason,notify_target FROM task_completions WHERE notify_requested=1 AND enqueued_at IS NULL ORDER BY id LIMIT 100")
            .fetch_all(&self.pool).await?)
    }
    pub async fn enqueued(&self, id: i64) -> Result<()> {
        sqlx::query("UPDATE task_completions SET enqueued_at=datetime('now') WHERE id=? AND enqueued_at IS NULL")
            .bind(id).execute(&self.pool).await?;
        Ok(())
    }
}
