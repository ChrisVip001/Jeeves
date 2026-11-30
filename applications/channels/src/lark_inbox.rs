//! Durable SQLite inbox for fragment reassembly on Lark's WebSocket long connection.
use anyhow::{Result, bail};
use sha2::{Digest, Sha256};
use sqlx::{
    Row, SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous},
};
use std::path::{Path, PathBuf};
use std::str::FromStr;

#[derive(Clone)]
pub struct LarkInbox {
    pool: SqlitePool,
}

impl LarkInbox {
    pub async fn for_account(home: &Path, app_id: &str) -> Result<Self> {
        let mut hasher = Sha256::new();
        hasher.update(app_id.as_bytes());
        let account = format!("{:x}", hasher.finalize());
        let path = home
            .join("gateway")
            .join("lark")
            .join(account)
            .join("inbox.sqlite3");
        Self::open(&path).await
    }

    pub async fn in_memory() -> Result<Self> {
        let opts = SqliteConnectOptions::from_str("sqlite::memory:")?
            .busy_timeout(std::time::Duration::from_millis(1500))
            .synchronous(SqliteSynchronous::Full);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await?;
        Self::init(pool).await
    }

    pub async fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
            }
        }
        let url = format!("sqlite://{}", path.display());
        let opts = SqliteConnectOptions::from_str(&url)?
            .create_if_missing(true)
            .busy_timeout(std::time::Duration::from_millis(1500))
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Full);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await?;
        Self::init(pool).await
    }

    pub fn default_home() -> PathBuf {
        jeeves_config::Settings::default().home
    }

    async fn init(pool: SqlitePool) -> Result<Self> {
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS incoming (
                id TEXT PRIMARY KEY,
                parts INTEGER NOT NULL,
                done INTEGER NOT NULL DEFAULT 0
            )",
        )
        .execute(&pool)
        .await?;
        sqlx::query(
            "CREATE INDEX IF NOT EXISTS pending_incoming ON incoming(done, id) WHERE done=0",
        )
        .execute(&pool)
        .await?;
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS fragments (
                id TEXT NOT NULL,
                seq INTEGER NOT NULL,
                body BLOB NOT NULL,
                PRIMARY KEY(id, seq)
            )",
        )
        .execute(&pool)
        .await?;
        Ok(Self { pool })
    }

    pub async fn admit(&self, id: &str, parts: i64, seq: i64, body: &[u8]) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("INSERT OR IGNORE INTO incoming(id, parts) VALUES(?, ?)")
            .bind(id)
            .bind(parts)
            .execute(&mut *tx)
            .await?;
        let row = sqlx::query("SELECT parts, done FROM incoming WHERE id=?")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
        let stored_parts: i64 = row.get("parts");
        let done: i64 = row.get("done");
        if done == 0 {
            if stored_parts != parts {
                bail!("inconsistent fragment count");
            }
            sqlx::query("INSERT OR IGNORE INTO fragments(id, seq, body) VALUES(?, ?, ?)")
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
        let rows = match id {
            None => {
                sqlx::query(
                    "SELECT i.id FROM incoming i JOIN fragments f ON f.id=i.id
                     WHERE i.done=0 GROUP BY i.id HAVING count(*)=i.parts ORDER BY i.rowid",
                )
                .fetch_all(&self.pool)
                .await?
            }
            Some(id) => {
                sqlx::query(
                    "SELECT i.id FROM incoming i JOIN fragments f ON f.id=i.id
                     WHERE i.done=0 AND i.id=? GROUP BY i.id HAVING count(*)=i.parts ORDER BY i.rowid",
                )
                .bind(id)
                .fetch_all(&self.pool)
                .await?
            }
        };
        Ok(rows.into_iter().map(|r| r.get::<String, _>("id")).collect())
    }

    pub async fn body(&self, id: &str) -> Result<Vec<u8>> {
        let rows = sqlx::query("SELECT body FROM fragments WHERE id=? ORDER BY seq")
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
        sqlx::query("UPDATE incoming SET done=1 WHERE id=?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM fragments WHERE id=?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
}
