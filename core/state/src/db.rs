//! Open `state.db` and initialize the Architecture 2.0 SQLite schema.

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};

/// Migration scripts are compiled into the binary for zero-lookup initialization.
static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// Open (creating if needed) `state.db` at `path` and run migrations.
pub async fn open(path: &Path) -> Result<SqlitePool> {
    open_layer(path, false).await
}

/// Open one scope database. Each connection has an immutable personal or tenant memory view.
pub async fn open_layer(path: &Path, tenant: bool) -> Result<SqlitePool> {
    if let Some(parent) = path.parent()
        && !parent.is_empty()
    {
        std::fs::create_dir_all(parent).with_context(|| {
            format!("could not create the state directory: {}", parent.display())
        })?;
    }

    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let options = SqliteConnectOptions::new()
        .filename(&absolute)
        .create_if_missing(true)
        .busy_timeout(Duration::from_secs(10))
        .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal);

    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options.clone())
        .await
        .with_context(|| format!("could not open database {}", absolute.display()))?;

    let applied = applied_version(&pool).await?;
    let target = known_schema_version();
    if applied > target {
        anyhow::bail!("database schema {applied} is newer than supported schema {target}");
    }
    MIGRATOR.run(&pool).await.context("migrations failed")?;
    pool.close().await;
    Ok(SqlitePoolOptions::new()
        .max_connections(8)
        .after_connect(move |conn, _| {
            Box::pin(async move {
                sqlx::query("CREATE TEMP TABLE memory_layer(name TEXT NOT NULL)")
                    .execute(&mut *conn)
                    .await?;
                sqlx::query("INSERT INTO memory_layer VALUES(?)")
                    .bind(if tenant { "tenant" } else { "personal" })
                    .execute(&mut *conn)
                    .await?;
                for statement in include_str!("../migrations/queries/memory_layer.sql").lines() {
                    sqlx::query(statement).execute(&mut *conn).await?;
                }
                Ok(())
            })
        })
        .connect_with(options)
        .await?)
}

async fn applied_version(pool: &SqlitePool) -> Result<i64> {
    let has_table: Option<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name = '_sqlx_migrations'",
    )
    .fetch_optional(pool)
    .await?;
    if has_table.is_none() {
        return Ok(0);
    }
    schema_version(pool).await
}

/// The newest migration applied to this database.
pub async fn schema_version(pool: &SqlitePool) -> Result<i64> {
    let version: Option<i64> = sqlx::query_scalar("SELECT MAX(version) FROM _sqlx_migrations")
        .fetch_one(pool)
        .await?;
    Ok(version.unwrap_or(0))
}

/// The newest migration this binary knows.
pub fn known_schema_version() -> i64 {
    MIGRATOR.iter().map(|m| m.version).max().unwrap_or(0)
}

/// A restarted Runtime must not inherit in-flight model attempts; they become interrupted for review.
pub async fn interrupt_in_flight_requests(pool: &SqlitePool) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE model_requests SET termination='interrupted' WHERE termination='in_flight'",
    )
    .execute(pool)
    .await?;
    Ok(())
}
