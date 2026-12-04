//! The checkpoint and the receiving inbox commit independently.
use anyhow::{Context, Result, ensure};
use jeeves_kernel::workflow::{Inbox, Operation, Receipt};
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions, SqliteSynchronous},
};
use std::path::Path;

async fn database(path: &Path, create: bool) -> Result<SqlitePool> {
    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(create)
        .synchronous(SqliteSynchronous::Full);
    Ok(SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?)
}

pub struct LocalInbox {
    db: SqlitePool,
    pub id: String,
}

impl LocalInbox {
    pub async fn open(dir: &Path, create: bool) -> Result<Self> {
        let db = database(&dir.join("inbox.sqlite"), create)
            .await
            .context("opening local receiver")?;
        if create && !sqlx::query_scalar::<_,bool>(
            "SELECT count(*)=2 FROM sqlite_schema WHERE type='table' AND name IN ('receiver','documents')"
        ).fetch_one(&db).await? {
            let mut tx = db.begin().await?;
            sqlx::query("CREATE TABLE IF NOT EXISTS receiver (singleton INTEGER PRIMARY KEY CHECK(singleton=1), id TEXT NOT NULL)").execute(&mut *tx).await?;
            sqlx::query("INSERT OR IGNORE INTO receiver VALUES (1, lower(hex(randomblob(16))))")
                .execute(&mut *tx)
                .await?;
            sqlx::query("CREATE TABLE IF NOT EXISTS documents (operation TEXT PRIMARY KEY, destination TEXT NOT NULL, body TEXT NOT NULL, receipt TEXT NOT NULL UNIQUE)").execute(&mut *tx).await?;
            tx.commit().await?;
        }
        let id = sqlx::query_scalar("SELECT id FROM receiver WHERE singleton=1")
            .fetch_one(&db)
            .await?;
        Ok(Self { db, id })
    }

    async fn document(&self, op: &Operation) -> Result<Option<(Operation, String)>> {
        ensure!(op.inbox == self.id, "different receiver identity");
        let row: Option<(String, String, String)> =
            sqlx::query_as("SELECT destination, body, receipt FROM documents WHERE operation=?")
                .bind(&op.id)
                .fetch_optional(&self.db)
                .await?;
        Ok(row.map(|(destination, body, receipt)| {
            (
                Operation {
                    id: op.id.clone(),
                    inbox: self.id.clone(),
                    destination,
                    body,
                },
                receipt,
            )
        }))
    }

    pub async fn read_delivered(&self, op: &Operation, receipt: &Receipt) -> Result<String> {
        let (received, id) = self
            .document(op)
            .await?
            .context("document missing from receiver")?;
        ensure!(
            received == *op
                && id == receipt.id
                && received.digest() == receipt.digest
                && received.id == receipt.operation,
            "received document differs from receipt"
        );
        Ok(received.body)
    }
}

impl Inbox for LocalInbox {
    async fn publish(&self, op: &Operation) -> Result<()> {
        ensure!(op.inbox == self.id, "different receiver identity");
        sqlx::query("INSERT INTO documents VALUES (?, ?, ?, lower(hex(randomblob(16)))) ON CONFLICT(operation) DO NOTHING")
            .bind(&op.id).bind(&op.destination).bind(&op.body).execute(&self.db).await?;
        Ok(())
    }

    async fn receipt(&self, op: &Operation) -> Result<Option<Receipt>> {
        Ok(self.document(op).await?.map(|(received, id)| Receipt {
            id,
            operation: received.id.clone(),
            digest: received.digest(),
        }))
    }
}
