//! Human-selected session policy. Missing rows preserve legacy runtime behavior.
use anyhow::{Result, ensure};
use sqlx::{FromRow, SqlitePool};

#[derive(Clone, FromRow)]
pub struct SessionPermissionRow {
    pub session_id: String,
    pub mode: String,
    pub revision: i32,
}

pub async fn load(pool: &SqlitePool) -> Result<Vec<SessionPermissionRow>> {
    Ok(
        sqlx::query_as("SELECT session_id, mode, revision FROM session_permissions")
            .fetch_all(pool)
            .await?,
    )
}

/// Only a newly created session receives the initial policy. Existing titles and policies
/// survive reopening, including a pre-existing session with no explicit policy.
pub async fn initialize(pool: &SqlitePool, session: &str, title: &str) -> Result<bool> {
    let named: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=? AND NULLIF(title,'') IS NOT NULL)",
    )
    .bind(session)
    .fetch_one(pool)
    .await?;
    if named {
        return Ok(false);
    }
    let mut tx = pool.begin().await?;
    let created = sqlx::query("INSERT INTO sessions(id,title,last_at) VALUES(?,?,datetime('now')) ON CONFLICT(id) DO NOTHING")
        .bind(session).bind(title).execute(&mut *tx).await?.rows_affected() == 1;
    if created {
        sqlx::query(
            "INSERT INTO session_permissions(session_id,mode,revision) VALUES(?,'standard',1)",
        )
        .bind(session)
        .execute(&mut *tx)
        .await?;
    } else {
        sqlx::query("UPDATE sessions SET title=? WHERE id=? AND NULLIF(title,'') IS NULL")
            .bind(title)
            .bind(session)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(created)
}

pub async fn save(pool: &SqlitePool, session_id: &str, mode: &str, expected: i32) -> Result<i32> {
    ensure!(
        matches!(mode, "readOnly" | "standard" | "fullAccess"),
        "Invalid permission mode"
    );
    let revision = expected
        .checked_add(1)
        .filter(|v| *v > 0)
        .ok_or_else(|| anyhow::anyhow!("Permission revision exhausted"))?;
    let changed = if expected == 0 {
        sqlx::query("INSERT INTO session_permissions(session_id,mode,revision) SELECT id,?,1 FROM sessions WHERE id=? ON CONFLICT(session_id) DO NOTHING")
            .bind(mode).bind(session_id).execute(pool).await?.rows_affected()
    } else {
        sqlx::query(
            "UPDATE session_permissions SET mode=?,revision=? WHERE session_id=? AND revision=?",
        )
        .bind(mode)
        .bind(revision)
        .bind(session_id)
        .bind(expected)
        .execute(pool)
        .await?
        .rows_affected()
    };
    ensure!(
        changed == 1,
        "Session missing or permission revision changed; reload the session policy"
    );
    Ok(revision)
}

pub async fn record_decision(
    pool: &SqlitePool,
    subject: &str,
    run: Option<&str>,
    action: &str,
    resource_digest: &str,
    decision: &str,
) -> Result<()> {
    sqlx::query("INSERT INTO authorization_decisions(subject,run_id,action,resource_digest,decision) VALUES(?,?,?,?,?)")
        .bind(subject).bind(run).bind(action).bind(resource_digest).bind(decision).execute(pool).await?;
    Ok(())
}
