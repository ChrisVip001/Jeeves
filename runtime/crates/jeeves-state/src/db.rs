//! Open state.db and migrate it to the latest schema.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};

/// Migration scripts are read in at compile time: the binary carries its schema, no runtime file lookup.
static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// Open (creating if needed) the state.db at `path`, and run all migrations.
pub async fn open(path: &Path) -> Result<SqlitePool> {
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
        .max_connections(8)
        .connect_with(options)
        .await
        .with_context(|| format!("could not open database {}", absolute.display()))?;

    let applied = applied_version(&pool).await?;
    let target = known_schema_version();
    if applied > target && !matches!(applied, 24 | 25) {
        anyhow::bail!("database schema {applied} is newer than supported schema {target}");
    }
    let legacy = if matches!(applied, 24 | 25) {
        let first: Option<Vec<u8>> =
            sqlx::query_scalar("SELECT checksum FROM _sqlx_migrations WHERE version=1")
                .fetch_optional(&pool)
                .await?;
        first.as_deref()
            != Some(
                MIGRATOR
                    .iter()
                    .next()
                    .context("missing baseline")?
                    .checksum
                    .as_ref(),
            )
    } else {
        false
    };
    if applied > 0 && (applied != target || legacy) {
        backup_before_upgrade(&pool, &absolute, target).await?;
    }
    if legacy {
        adopt_incremental_baseline(&pool).await?;
    }
    if applied == 21 {
        adopt_browser_development_history(&pool).await?;
    }
    MIGRATOR.run(&pool).await.context("migrations failed")?;
    Ok(pool)
}

/// Where the copy taken before migrating to `version` lives: `state.db.pre-<version>`.
pub fn backup_path(db: &Path, version: i64) -> PathBuf {
    let mut name = db.as_os_str().to_os_string();
    name.push(format!(".pre-{version}"));
    PathBuf::from(name)
}

async fn backup_before_upgrade(pool: &SqlitePool, db: &Path, target: i64) -> Result<()> {
    let dest = backup_path(db, target);
    if dest.try_exists()? {
        return Ok(());
    }
    let staging =
        tempfile::NamedTempFile::new_in(db.parent().context("missing database directory")?)?;
    snapshot(pool, staging.path()).await?;
    match staging.persist_noclobber(&dest) {
        Ok(_) => eprintln!(
            "(jeeves) pre-migration snapshot saved at {}",
            dest.display()
        ),
        Err(err) if err.error.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(err) => return Err(err.into()),
    }
    Ok(())
}

/// A development home applied the exact browser migration before research evidence took slot 21.
async fn adopt_browser_development_history(pool: &SqlitePool) -> Result<()> {
    use sqlx::migrate::Migrate;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let browser = MIGRATOR
        .iter()
        .find(|m| m.version == 22)
        .context("missing browser migration")?;
    let recorded: Option<Vec<u8>> = sqlx::query_scalar("SELECT checksum FROM _sqlx_migrations WHERE version=21 AND success=1 AND description='browser provider'")
        .fetch_optional(&mut *tx).await?;
    if recorded.as_deref() != Some(browser.checksum.as_ref()) {
        return Ok(());
    }
    let previous: Vec<(i64,Vec<u8>)> = sqlx::query_as("SELECT version,checksum FROM _sqlx_migrations WHERE success=1 AND version<21 ORDER BY version")
        .fetch_all(&mut *tx).await?;
    anyhow::ensure!(
        previous
            .iter()
            .map(|(v, hash)| (*v, hash.as_slice()))
            .eq(MIGRATOR
                .iter()
                .filter(|m| m.version < 21)
                .map(|m| (m.version, m.checksum.as_ref()))),
        "Unrecognized history before the browser migration"
    );
    let matches: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pragma_table_info('browser_sessions') WHERE name='provider' AND type='TEXT' AND [notnull]=1 AND dflt_value=?) AND NOT EXISTS(SELECT 1 FROM sqlite_master WHERE name='research_evidence')")
        .bind("'local'").fetch_one(&mut *tx).await?;
    anyhow::ensure!(
        matches,
        "Browser migration history differs from the stored schema"
    );
    sqlx::query("UPDATE _sqlx_migrations SET version=22 WHERE version=21")
        .execute(&mut *tx)
        .await?;
    let evidence = MIGRATOR
        .iter()
        .find(|m| m.version == 21)
        .context("missing evidence migration")?;
    tx.apply(evidence).await?;
    tx.commit().await?;
    Ok(())
}

/// Adopt the two released incremental histories whose final schema matches the squashed baseline.
async fn adopt_incremental_baseline(pool: &SqlitePool) -> Result<()> {
    use sha2::{Digest, Sha256};
    let baseline = MIGRATOR
        .iter()
        .find(|m| m.version == 1)
        .context("missing baseline")?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let rows: Vec<(i64, bool, Vec<u8>)> =
        sqlx::query_as("SELECT version,success,checksum FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&mut *tx)
            .await?;
    if rows.first().is_some_and(|(v, ok, hash)| {
        *v == 1 && *ok && hash.as_slice() == baseline.checksum.as_ref()
    }) {
        tx.commit().await?;
        return Ok(());
    }
    let mut digest = Sha256::new();
    for (i, (version, ok, checksum)) in rows.iter().enumerate() {
        anyhow::ensure!(
            *version == i as i64 + 1 && *ok && checksum.len() == 48,
            "Incomplete incremental migration history"
        );
        digest.update(checksum);
    }
    let fingerprint = format!("{:x}", digest.finalize());
    anyhow::ensure!(
        matches!(
            (rows.len(), fingerprint.as_str()),
            (
                24,
                "ac39a792c93e6ad22d026cd7adf213840c40ee7456406c0ae17fde6dd30f3509"
            ) | (
                25,
                "489d2a9dafb6c1b1a667ad705ed8d26f0d8ac0bcc2acfca966d9a11f2ce39bb4"
            )
        ),
        "Unrecognized incremental schema history; preserve this database and use the matching Jeeves release"
    );
    if rows.len() == 24 {
        sqlx::query("CREATE TABLE historical_session_origins AS SELECT id,forked_from FROM sessions WHERE forked_from IS NOT NULL").execute(&mut *tx).await?;
        sqlx::query("ALTER TABLE sessions DROP COLUMN forked_from")
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query("CREATE TABLE historical_schema_migrations AS SELECT * FROM _sqlx_migrations")
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM _sqlx_migrations WHERE version<>1")
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE _sqlx_migrations SET checksum=?,description=? WHERE version=1")
        .bind(baseline.checksum.as_ref())
        .bind(baseline.description.as_ref())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// Newest applied migration, or 0 when the migrations table does not exist yet.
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

/// Write a consistent copy of the open database to `dest` (`VACUUM INTO`: safe while other
/// connections write) and return its schema version — the newest migration it carries.
pub async fn snapshot(pool: &SqlitePool, dest: &Path) -> Result<i64> {
    sqlx::query("VACUUM INTO ?")
        .bind(dest.to_string_lossy().to_string())
        .execute(pool)
        .await
        .with_context(|| format!("could not snapshot the database to {}", dest.display()))?;
    schema_version(pool).await
}

/// Copy the source schema as it stands. A backup must never migrate the source home.
pub async fn export_snapshot(source: &Path, dest: &Path) -> Result<i64> {
    if !source.try_exists()? {
        let pool = open(dest).await?;
        pool.close().await;
    } else {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(SqliteConnectOptions::new().filename(source).read_only(true))
            .await?;
        sqlx::query("VACUUM INTO ?")
            .bind(dest.to_string_lossy().as_ref())
            .execute(&pool)
            .await?;
        pool.close().await;
    }
    snapshot_version(dest).await
}

/// Verify the migrated staging database and checkpoint it into one portable file before publication.
pub async fn seal_import(path: &Path) -> Result<()> {
    use sqlx::{Connection, SqliteConnection};
    let mut conn =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(path)).await?;
    let mode: String = sqlx::query_scalar("PRAGMA journal_mode=DELETE")
        .fetch_one(&mut conn)
        .await?;
    anyhow::ensure!(mode == "delete", "Could not seal the staged WAL");
    let integrity: Vec<String> = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_all(&mut conn)
        .await?;
    anyhow::ensure!(
        integrity == ["ok"],
        "Staged database failed integrity checking"
    );
    let violation = sqlx::query("PRAGMA foreign_key_check")
        .fetch_optional(&mut conn)
        .await?;
    anyhow::ensure!(
        violation.is_none(),
        "Staged database contains a broken foreign key"
    );
    conn.close().await?;
    Ok(())
}

/// Inspect an exported database before migration. Opening read-only never creates a fresh store.
pub async fn snapshot_version(path: &Path) -> Result<i64> {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(SqliteConnectOptions::new().filename(path).read_only(true))
        .await?;
    let version = schema_version(&pool).await;
    pool.close().await;
    version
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

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::migrate::Migrate;

    #[tokio::test]
    async fn the_exact_development_browser_history_upgrades_without_migrating_the_export_source()
    -> Result<()> {
        let directory = tempfile::tempdir()?;
        let original = directory.path().join("original.db");
        let pool = SqlitePool::connect_with(
            SqliteConnectOptions::new()
                .filename(&original)
                .create_if_missing(true),
        )
        .await?;
        let mut conn = pool.acquire().await?;
        conn.ensure_migrations_table().await?;
        for migration in MIGRATOR
            .iter()
            .filter(|m| m.version < 21 || m.version == 22)
        {
            conn.apply(migration).await?;
        }
        sqlx::query("UPDATE _sqlx_migrations SET version=21 WHERE version=22")
            .execute(&mut *conn)
            .await?;
        drop(conn);
        pool.close().await;
        let copy = directory.path().join("copy.db");
        assert_eq!(export_snapshot(&original, &copy).await?, 21);
        for _ in 0..2 {
            let imported = open(&copy).await?;
            assert_eq!(schema_version(&imported).await?, known_schema_version());
            let descriptions: Vec<String> = sqlx::query_scalar("SELECT description FROM _sqlx_migrations WHERE version IN (21,22) ORDER BY version").fetch_all(&imported).await?;
            assert_eq!(descriptions, ["research evidence", "browser provider"]);
            imported.close().await;
        }
        assert_eq!(snapshot_version(&original).await?, 21);
        assert_eq!(
            snapshot_version(&backup_path(&copy, known_schema_version())).await?,
            21
        );
        Ok(())
    }

    #[tokio::test]
    async fn v22_checkpoint_survives_upgrade_backup_and_reopen() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("state.db");
        let pool = SqlitePool::connect_with(
            SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true),
        )
        .await?;
        let mut conn = pool.acquire().await?;
        conn.ensure_migrations_table().await?;
        for migration in MIGRATOR.iter().filter(|m| m.version <= 22) {
            conn.apply(migration).await?;
        }
        drop(conn);
        let transcript = r#"[{"role":"user","content":[{"type":"text","text":"延续原委托"}]}]"#;
        sqlx::query("INSERT INTO sessions(id,title) VALUES('chat','开发会话')")
            .execute(&pool)
            .await?;
        sqlx::query("INSERT INTO turn_checkpoints(turn_id,session_id,user_message,messages_json,iterations,status) VALUES('old','chat','原委托',?,2,'open')")
            .bind(transcript).execute(&pool).await?;
        pool.close().await;
        for _ in 0..2 {
            let upgraded = open(&path).await?;
            let row = crate::Checkpoints::new(upgraded.clone())
                .get("old")
                .await?
                .unwrap();
            assert!(row.start_input_json.is_none());
            assert_eq!(
                (
                    row.turn_id.as_str(),
                    row.session_id.as_str(),
                    row.user_message.as_str(),
                    row.messages_json.as_str(),
                    row.iterations,
                    row.status.as_str()
                ),
                ("old", "chat", "原委托", transcript, 2, "open")
            );
            let title: String = sqlx::query_scalar("SELECT title FROM sessions WHERE id='chat'")
                .fetch_one(&upgraded)
                .await?;
            assert_eq!(title, "开发会话");
            assert_eq!(schema_version(&upgraded).await?, known_schema_version());
            upgraded.close().await;
        }
        let backup = backup_path(&path, known_schema_version());
        assert_eq!(snapshot_version(&backup).await?, 22);
        let original =
            SqlitePool::connect_with(SqliteConnectOptions::new().filename(backup).read_only(true))
                .await?;
        let saved: String =
            sqlx::query_scalar("SELECT messages_json FROM turn_checkpoints WHERE turn_id='old'")
                .fetch_one(&original)
                .await?;
        assert_eq!(saved, transcript);
        original.close().await;
        Ok(())
    }
}
