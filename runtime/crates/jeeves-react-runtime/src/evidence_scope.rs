//! An owner's optional read scope narrows both the visible schemas and executable calls.
use anyhow::{Result, ensure};
pub use jeeves_protocol::EvidenceReads;
use sqlx::{SqliteConnection, SqlitePool};

pub(crate) fn check_acceptance(
    checks: &[jeeves_verification::verify::Acceptance],
) -> Result<(), String> {
    use jeeves_verification::verify::Acceptance;
    if checks.iter().any(|check| {
        !matches!(
            check,
            Acceptance::ToolsOk { .. } | Acceptance::ReceiptConfirmed { .. }
        )
    }) {
        return Err("Evidence-only tasks require acceptance from recorded tools or receipts. A separate file or command check would read outside the task's tool grants".into());
    }
    Ok(())
}

pub async fn save(
    conn: &mut SqliteConnection,
    task: &str,
    reads: &EvidenceReads,
    acceptance: &str,
) -> Result<()> {
    let checks =
        jeeves_verification::verify::parse_checked(acceptance).map_err(anyhow::Error::msg)?;
    check_acceptance(&checks).map_err(anyhow::Error::msg)?;
    for (tool, arguments) in reads {
        ensure!(
            !tool.trim().is_empty() && !arguments.is_empty(),
            "Each evidence tool needs a name and at least one exact argument object"
        );
    }
    sqlx::query("UPDATE agent_tasks SET evidence_reads=? WHERE id=?")
        .bind(serde_json::to_string(reads)?)
        .bind(task)
        .execute(conn)
        .await?;
    Ok(())
}

pub async fn load(pool: &SqlitePool, task: &str) -> Result<Option<EvidenceReads>> {
    let raw: Option<String> =
        sqlx::query_scalar("SELECT evidence_reads FROM agent_tasks WHERE id=?")
            .bind(task)
            .fetch_one(pool)
            .await?;
    Ok(raw.map(|json| serde_json::from_str(&json)).transpose()?)
}
