//! The checkpoint and the receiving inbox commit independently.
use anyhow::{Context, Result, ensure};
use jeeves_kernel::workflow::{Assignment, Inbox, Journal, Operation, Receipt, Run};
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

pub struct Runs(SqlitePool);

impl Runs {
    pub async fn open(dir: &Path, create: bool) -> Result<Self> {
        let db = database(&dir.join("runs.sqlite"), create).await?;
        if create {
            sqlx::query("CREATE TABLE IF NOT EXISTS runs (id TEXT PRIMARY KEY, revision INTEGER NOT NULL, version INTEGER NOT NULL, checkpoint TEXT NOT NULL)")
                .execute(&db).await?;
        }
        Ok(Self(db))
    }

    pub async fn admit(&self, assignment: Assignment) -> Result<Run> {
        let execution_id = sqlx::query_scalar("SELECT lower(hex(randomblob(16)))")
            .fetch_one(&self.0)
            .await?;
        let run = Run::new(execution_id, assignment)?;
        sqlx::query("INSERT INTO runs VALUES (?, 0, 1, ?) ON CONFLICT(id) DO NOTHING")
            .bind(&run.assignment.id)
            .bind(serde_json::to_string(&run)?)
            .execute(&self.0)
            .await?;
        let stored = self.load(&run.assignment.id).await?;
        ensure!(
            stored.assignment == run.assignment,
            "run ID already binds a different assignment"
        );
        Ok(stored)
    }

    pub async fn load(&self, id: &str) -> Result<Run> {
        let (version, revision, json): (i64, i64, String) =
            sqlx::query_as("SELECT version, revision, checkpoint FROM runs WHERE id=?")
                .bind(id)
                .fetch_one(&self.0)
                .await
                .context("loading Engine run")?;
        ensure!(version == 1, "unsupported checkpoint version {version}");
        let run: Run = serde_json::from_str(&json)?;
        ensure!(
            revision == run.revision && run.assignment.id == id,
            "checkpoint identity mismatch"
        );
        Ok(run)
    }
}

impl Journal for Runs {
    async fn save(&self, run: &Run, previous: i64) -> Result<()> {
        let written = sqlx::query(
            "UPDATE runs SET revision=?, checkpoint=? WHERE id=? AND version=1 AND revision=?",
        )
        .bind(run.revision)
        .bind(serde_json::to_string(run)?)
        .bind(&run.assignment.id)
        .bind(previous)
        .execute(&self.0)
        .await?;
        ensure!(written.rows_affected() == 1, "stale Engine revision");
        Ok(())
    }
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
