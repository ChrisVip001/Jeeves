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
    registry: &jeeves_tools::ToolRegistry,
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
    registry.evidence_view(reads)?;
    let bindings = registry.evidence_bindings(reads)?;
    sqlx::query("UPDATE agent_tasks SET evidence_bindings=?,evidence_reads=? WHERE id=?")
        .bind(serde_json::to_string(&bindings)?)
        .bind(serde_json::to_string(reads)?)
        .bind(task)
        .execute(conn)
        .await?;
    Ok(())
}

pub const REVIEW: &str = "Evidence grant requires review";

#[derive(Debug)]
pub struct ReviewRequired(String);

impl std::fmt::Display for ReviewRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for ReviewRequired {}

pub async fn resolve(
    pool: &SqlitePool,
    run: &str,
    registry: &jeeves_tools::ToolRegistry,
) -> Result<Option<EvidenceReads>> {
    let (turn, raw, saved): (String, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT coalesce(r.turn_id,r.id),t.evidence_reads,t.evidence_bindings
         FROM agent_tasks t JOIN task_runs r ON r.task_id=t.id WHERE r.id=?",
    )
    .bind(run)
    .fetch_one(pool)
    .await?;
    let checked = match (raw, saved) {
        (None, None) => return Ok(None),
        (Some(reads), Some(bindings)) => verify(&reads, &bindings, registry),
        _ => Err(anyhow::anyhow!(
            "Original evidence grant or source binding is missing"
        )),
    };
    match checked {
        Ok(reads) => Ok(Some(reads)),
        Err(error) => {
            let reason = format!("{REVIEW}: {error}");
            jeeves_state::Checkpoints::new(pool.clone())
                .review(&turn, Some(run), &reason)
                .await?;
            Err(ReviewRequired(reason).into())
        }
    }
}

fn verify(raw: &str, saved: &str, registry: &jeeves_tools::ToolRegistry) -> Result<EvidenceReads> {
    let reads = serde_json::from_str(raw)?;
    let pinned = serde_json::from_str(saved)?;
    jeeves_tools::evidence::verify(&pinned, &registry.evidence_bindings(&reads)?)?;
    Ok(reads)
}
