//! First-class outbound `Delivery` ledger with idempotency keys.

use anyhow::Result;
use sqlx::{FromRow, SqlitePool};

/// Persisted delivery row mapped from `deliveries`.
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct DeliveryRow {
    pub id: String,
    pub target_kind: String,
    pub target_address: String,
    pub idempotency_key: String,
    pub task_id: Option<String>,
    pub run_id: Option<String>,
    pub payload_json: String,
    pub state: String,
    pub remote_id: Option<String>,
    pub error: Option<String>,
    pub created_at: String,
    pub delivered_at: Option<String>,
}

const COLS: &str = "id, target_kind, target_address, idempotency_key, task_id, run_id, \
                    payload_json, state, remote_id, error, created_at, delivered_at";

/// Input struct for idempotent outbound `Deliveries::enqueue`.
#[derive(Debug, Clone, Copy)]
pub struct NewDelivery<'a> {
    pub id: &'a str,
    pub target_kind: &'a str,
    pub target_address: &'a str,
    pub idempotency_key: &'a str,
    pub task_id: Option<&'a str>,
    pub run_id: Option<&'a str>,
    pub payload_json: &'a str,
}

/// Store for idempotent outbound channel/file/webhook deliveries.
#[derive(Clone)]
pub struct Deliveries {
    pool: SqlitePool,
}

impl Deliveries {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    /// Enqueue once for `idempotency_key`. Returns the existing row when already present.
    pub async fn enqueue(&self, delivery: NewDelivery<'_>) -> Result<(DeliveryRow, bool)> {
        let inserted = sqlx::query(
            "INSERT INTO deliveries (id, target_kind, target_address, idempotency_key, task_id, run_id, payload_json)
             VALUES (?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(idempotency_key) DO NOTHING",
        )
        .bind(delivery.id)
        .bind(delivery.target_kind)
        .bind(delivery.target_address)
        .bind(delivery.idempotency_key)
        .bind(delivery.task_id)
        .bind(delivery.run_id)
        .bind(delivery.payload_json)
        .execute(&self.pool)
        .await?
        .rows_affected()
            == 1;

        let row = self
            .get_by_key(delivery.idempotency_key)
            .await?
            .ok_or_else(|| anyhow::anyhow!("delivery vanished after enqueue"))?;
        Ok((row, inserted))
    }

    pub async fn get_by_key(&self, idempotency_key: &str) -> Result<Option<DeliveryRow>> {
        Ok(sqlx::query_as::<_, DeliveryRow>(&format!(
            "SELECT {COLS} FROM deliveries WHERE idempotency_key = ?"
        ))
        .bind(idempotency_key)
        .fetch_optional(&self.pool)
        .await?)
    }

    pub async fn mark_sending(&self, idempotency_key: &str) -> Result<bool> {
        Ok(sqlx::query(
            "UPDATE deliveries SET state = 'sending'
             WHERE idempotency_key = ? AND state = 'pending'",
        )
        .bind(idempotency_key)
        .execute(&self.pool)
        .await?
        .rows_affected()
            == 1)
    }

    pub async fn confirm(&self, idempotency_key: &str, remote_id: Option<&str>) -> Result<bool> {
        Ok(sqlx::query(
            "UPDATE deliveries
             SET state = 'delivered', remote_id = ?, delivered_at = datetime('now'), error = NULL
             WHERE idempotency_key = ? AND state IN ('pending', 'sending')",
        )
        .bind(remote_id)
        .bind(idempotency_key)
        .execute(&self.pool)
        .await?
        .rows_affected()
            == 1)
    }

    pub async fn fail(&self, idempotency_key: &str, error: &str) -> Result<bool> {
        Ok(sqlx::query(
            "UPDATE deliveries SET state = 'failed', error = ?
             WHERE idempotency_key = ? AND state IN ('pending', 'sending')",
        )
        .bind(error)
        .bind(idempotency_key)
        .execute(&self.pool)
        .await?
        .rows_affected()
            == 1)
    }

    pub async fn list_for_task(&self, task_id: &str) -> Result<Vec<DeliveryRow>> {
        Ok(sqlx::query_as::<_, DeliveryRow>(&format!(
            "SELECT {COLS} FROM deliveries WHERE task_id = ? ORDER BY created_at DESC, rowid DESC"
        ))
        .bind(task_id)
        .fetch_all(&self.pool)
        .await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn idempotency_key_dedupes_outbound_delivery() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::open(&dir.path().join("state.db")).await.unwrap();
        let deliveries = Deliveries::new(pool);

        let (first, created_first) = deliveries
            .enqueue(NewDelivery {
                id: "del-1",
                target_kind: "lark",
                target_address: "chat-99",
                idempotency_key: "key-abc",
                task_id: None,
                run_id: None,
                payload_json: r#"{"text":"hi"}"#,
            })
            .await
            .unwrap();
        assert!(created_first);
        assert_eq!(first.state, "pending");

        let (dup, created_dup) = deliveries
            .enqueue(NewDelivery {
                id: "del-2",
                target_kind: "lark",
                target_address: "chat-99",
                idempotency_key: "key-abc",
                task_id: None,
                run_id: None,
                payload_json: r#"{"text":"hi"}"#,
            })
            .await
            .unwrap();
        assert!(!created_dup);
        assert_eq!(dup.id, "del-1");

        assert!(deliveries.mark_sending("key-abc").await.unwrap());
        assert!(
            deliveries
                .confirm("key-abc", Some("msg-555"))
                .await
                .unwrap()
        );
        let final_row = deliveries.get_by_key("key-abc").await.unwrap().unwrap();
        assert_eq!(final_row.state, "delivered");
        assert_eq!(final_row.remote_id.as_deref(), Some("msg-555"));
    }
}
