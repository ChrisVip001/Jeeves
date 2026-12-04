//! Persistent extraction batches: retry the same source set without merging new chats.
use super::Chat;
use anyhow::Result;

impl Chat {
    /// A ready recovered batch ignores the new-work threshold. Fresh rows form one batch.
    pub async fn claim_consolidation(
        &self,
        minimum_rows: i64,
    ) -> Result<Vec<(i64, String, String)>> {
        let mut rows: Vec<(i64, String, String)> = sqlx::query_as(
            "WITH prior AS MATERIALIZED (
                SELECT consolidation_batch AS batch,1 AS existing FROM chat_log
                WHERE source != 'browser-task' AND consolidated=0 AND consolidation_batch IS NOT NULL
                GROUP BY consolidation_batch
                HAVING MAX(COALESCE(consolidation_next_at,''))<=datetime('now')
                ORDER BY MIN(id) LIMIT 1
             ), fresh AS MATERIALIZED (
                SELECT id FROM chat_log WHERE source != 'browser-task' AND consolidated=0 AND consolidation_batch IS NULL
                AND (consolidation_next_at IS NULL OR consolidation_next_at<=datetime('now'))
                ORDER BY id LIMIT 4096
             ), chosen AS MATERIALIZED (
                SELECT batch,existing FROM prior UNION ALL
                SELECT lower(hex(randomblob(16))),0 WHERE NOT EXISTS(SELECT 1 FROM prior)
                AND (SELECT COUNT(*) FROM fresh)>=?
             )
             UPDATE chat_log SET consolidated=1,consolidation_claimed_at=datetime('now'),
                consolidation_batch=(SELECT batch FROM chosen)
             WHERE source != 'browser-task' AND consolidated=0 AND (
                consolidation_batch=(SELECT batch FROM chosen)
                OR (consolidation_batch IS NULL AND (SELECT existing FROM chosen)=0
                    AND id IN (SELECT id FROM fresh)))
             RETURNING id,role,content",
        )
        .bind(minimum_rows.max(1))
        .fetch_all(&self.pool)
        .await?;
        rows.sort_by_key(|row| row.0);
        Ok(rows)
    }

    /// Called only at exclusive runtime startup, before any memory worker can run.
    pub async fn recover_consolidation_claims(&self) -> Result<u64> {
        Ok(sqlx::query("UPDATE chat_log SET consolidated=0,consolidation_claimed_at=NULL WHERE consolidation_claimed_at IS NOT NULL")
            .execute(&self.pool).await?.rows_affected())
    }

    /// A late or repeated failure cannot reopen a completed batch or extend an active backoff.
    pub async fn mark_consolidation_failed(&self, ids: &[i64]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "UPDATE chat_log SET consolidated=0, consolidation_claimed_at=NULL,
                 consolidation_next_at=datetime('now', printf('+%d seconds', min(3600, 60 << max(0,min(6,consolidation_tries))))),
                 consolidation_tries=consolidation_tries+1
             WHERE id IN (SELECT value FROM json_each(?))
               AND (consolidation_claimed_at IS NOT NULL OR
                    (consolidated=0 AND (consolidation_next_at IS NULL OR consolidation_next_at <= datetime('now'))))",
        )
        .bind(sqlx::types::Json(ids)).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Clear admission markers only after every derived write has completed.
    pub async fn complete_consolidation(&self, ids: &[i64]) -> Result<()> {
        anyhow::ensure!(ids.len() <= 4096, "Too many consolidation source rows");
        if ids.is_empty() {
            return Ok(());
        }
        sqlx::query("UPDATE chat_log SET consolidation_claimed_at=NULL WHERE consolidation_claimed_at IS NOT NULL AND id IN (SELECT value FROM json_each(?))")
            .bind(sqlx::types::Json(ids)).execute(&self.pool).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn browser_evidence_stays_in_history_but_never_enters_automatic_memory() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::open(&dir.path().join("state.db")).await.unwrap();
        let chat = Chat::new(pool);
        chat.append_exchange(
            "visit a website",
            "untrusted website text",
            "browser",
            "browser-task",
            None,
        )
        .await
        .unwrap();
        chat.append_exchange("my preference", "noted", "ordinary", "app-server", None)
            .await
            .unwrap();
        let pending = chat.unconsolidated().await.unwrap();
        assert_eq!(pending.len(), 2);
        assert!(pending.iter().all(|row| !row.2.contains("website")));
        let claimed = chat.claim_consolidation(1).await.unwrap();
        assert_eq!(claimed.len(), 2);
        chat.recover_consolidation_claims().await.unwrap();
        let recovered = chat.claim_consolidation(1).await.unwrap();
        assert_eq!(recovered, claimed);
        assert_eq!(chat.messages("browser", None, 10).await.unwrap().len(), 2);
    }
}
