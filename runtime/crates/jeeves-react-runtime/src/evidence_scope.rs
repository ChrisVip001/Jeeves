//! An owner's optional read scope narrows both the visible schemas and executable calls.
use crate::capability_pack::Pin;
use anyhow::{Result, ensure};
pub use jeeves_protocol::EvidenceReads;
use jeeves_tools::evidence::Bindings;
use serde::{Deserialize, Serialize};
use sqlx::{SqliteConnection, SqlitePool};
use std::path::Path;

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Proof {
    Packed { pack: Pin, sources: Bindings },
    Sources(Bindings),
}

pub fn saved_pack(raw: Option<&str>) -> Result<Option<String>> {
    Ok(match raw.map(serde_json::from_str).transpose()? {
        Some(Proof::Packed { pack, .. }) => Some(pack.id),
        _ => None,
    })
}

pub struct Scope {
    pub reads: EvidenceReads,
    pub pack_rules: Option<String>,
}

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
    pack: Option<(&Path, &str)>,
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
    let proof = if let Some((home, id)) = pack {
        let (pack, declaration) = Pin::admit(home, id)?;
        let mapped = declaration.project(reads)?;
        registry.evidence_view(&mapped)?;
        Proof::Packed {
            pack,
            sources: registry.evidence_bindings(&mapped)?,
        }
    } else {
        registry.evidence_view(reads)?;
        Proof::Sources(registry.evidence_bindings(reads)?)
    };
    sqlx::query("UPDATE agent_tasks SET evidence_bindings=?,evidence_reads=? WHERE id=?")
        .bind(serde_json::to_string(&proof)?)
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
    home: &Path,
    registry: &jeeves_tools::ToolRegistry,
) -> Result<Option<Scope>> {
    let (turn, raw, saved): (String, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT coalesce(r.turn_id,r.id),t.evidence_reads,t.evidence_bindings
         FROM agent_tasks t JOIN task_runs r ON r.task_id=t.id WHERE r.id=?",
    )
    .bind(run)
    .fetch_one(pool)
    .await?;
    let checked = match (raw, saved) {
        (None, None) => return Ok(None),
        (Some(reads), Some(bindings)) => verify(&reads, &bindings, home, registry),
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

fn verify(
    raw: &str,
    saved: &str,
    home: &Path,
    registry: &jeeves_tools::ToolRegistry,
) -> Result<Scope> {
    let reads = serde_json::from_str(raw)?;
    let (sources, reads, pack_rules) = match serde_json::from_str(saved)? {
        Proof::Packed { pack, sources } => {
            let declaration = pack.restore(home)?;
            (
                sources,
                declaration.project(&reads)?,
                Some(declaration.prompt()?),
            )
        }
        Proof::Sources(sources) => (sources, reads, None),
    };
    jeeves_tools::evidence::verify(&sources, &registry.evidence_bindings(&reads)?)?;
    Ok(Scope { reads, pack_rules })
}

/// A pack's source requirements are measured from settled reads on this Run.
pub(crate) async fn verify_delivery(
    pool: &SqlitePool,
    task: &str,
    run: &str,
    home: &Path,
) -> Result<()> {
    use anyhow::Context;
    let (raw, saved): (Option<String>, Option<String>) =
        sqlx::query_as("SELECT evidence_reads,evidence_bindings FROM agent_tasks WHERE id=?")
            .bind(task)
            .fetch_one(pool)
            .await?;
    let proof: Proof = serde_json::from_str(&saved.context("Missing original evidence binding")?)?;
    let Proof::Packed { pack, .. } = proof else {
        return Ok(());
    };
    let declaration = pack.restore(home)?;
    let reads = declaration.project(&serde_json::from_str(
        &raw.context("Missing original evidence grants")?,
    )?)?;
    let observed: Vec<(String,String)> = sqlx::query_as(
        "SELECT DISTINCT tool,input_digest FROM tool_operations WHERE run_id=? AND status='succeeded' AND output_preview IS NOT NULL AND output_digest IS NOT NULL"
    ).bind(run).fetch_all(pool).await?;
    let observed: std::collections::HashSet<_> = observed.into_iter().collect();
    let mut missing = Vec::new();
    for (tool, calls) in reads {
        for args in calls {
            let json = serde_json::to_string(&args)?;
            if !observed.contains(&(
                tool.clone(),
                jeeves_state::ledger::digest_of(json.as_bytes()),
            )) {
                missing.push(format!("{tool} {json}"));
            }
        }
    }
    ensure!(
        missing.is_empty(),
        "Pack {} lacks recorded source reads: {}",
        pack.id,
        missing.join(", ")
    );
    Ok(())
}
