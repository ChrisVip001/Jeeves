//! Account-scoped fragment admission and completed message deduplication.
use anyhow::{Result, bail};
use sqlx::{Row, SqlitePool};

#[derive(Clone)]
pub struct ChannelInbox {
    pool: SqlitePool,
    account: String,
}

impl ChannelInbox {
    pub fn new(pool: SqlitePool, account: &str) -> Self {
        Self {
            pool,
            account: account.into(),
        }
    }
    pub async fn admit(&self, id: &str, parts: i64, seq: i64, body: &[u8]) -> Result<()> {
        anyhow::ensure!(
            parts > 0 && (0..parts).contains(&seq),
            "Invalid fragment coordinates"
        );
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query("INSERT OR IGNORE INTO personal_ops_channel_incoming(account,id, parts) VALUES(?, ?, ?)")
            .bind(&self.account)
            .bind(id)
            .bind(parts)
            .execute(&mut *tx)
            .await?;
        let row = sqlx::query(
            "SELECT parts, done FROM personal_ops_channel_incoming WHERE account=? AND id=?",
        )
        .bind(&self.account)
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        let stored_parts: i64 = row.get("parts");
        let done: i64 = row.get("done");
        if done == 0 {
            if stored_parts != parts {
                bail!("inconsistent fragment count");
            }
            sqlx::query(
                "INSERT OR IGNORE INTO personal_ops_channel_fragments(account,id, seq, body) VALUES(?, ?, ?, ?)",
            )
            .bind(&self.account)
            .bind(id)
            .bind(seq)
            .bind(body)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn ready(&self, id: Option<&str>) -> Result<Vec<String>> {
        Ok(sqlx::query_scalar("SELECT i.id FROM personal_ops_channel_incoming i JOIN personal_ops_channel_fragments f ON f.account=i.account AND f.id=i.id
            WHERE i.account=?1 AND i.done=0 AND (?2 IS NULL OR i.id=?2)
            GROUP BY i.account,i.id HAVING count(*)=i.parts ORDER BY i.rowid").bind(&self.account).bind(id).fetch_all(&self.pool).await?)
    }
    pub async fn body(&self, id: &str) -> Result<Vec<u8>> {
        let rows = sqlx::query(
            "SELECT body FROM personal_ops_channel_fragments WHERE account=? AND id=? ORDER BY seq",
        )
        .bind(&self.account)
        .bind(id)
        .fetch_all(&self.pool)
        .await?;
        let mut out = Vec::new();
        for row in rows {
            out.extend_from_slice(row.get::<Vec<u8>, _>("body").as_slice());
        }
        Ok(out)
    }

    pub async fn finish(&self, id: &str) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("UPDATE personal_ops_channel_incoming SET done=1 WHERE account=? AND id=?")
            .bind(&self.account)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM personal_ops_channel_fragments WHERE account=? AND id=?")
            .bind(&self.account)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
}
