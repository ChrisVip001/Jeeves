//! An owner's optional read scope narrows both the visible schemas and executable calls.
use crate::capability_pack::Pin;
use anyhow::{Result, ensure};
pub use jeeves_protocol::EvidenceReads;
use jeeves_tool_api::evidence::Bindings;
use serde::{Deserialize, Serialize};
use sqlx::{SqliteConnection, SqlitePool};
use std::path::Path;

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Proof {
    Public {
        public_research: crate::public_research::Contract,
    },
    Packed {
        pack: Pin,
        sources: Bindings,
    },
    Sources(Bindings),
}

pub fn same_grant(
    stored: Option<&str>,
    proof: Option<&str>,
    reads: Option<&EvidenceReads>,
    pack: Option<&str>,
    goal: &str,
) -> Result<bool> {
    let proof = proof.map(serde_json::from_str).transpose()?;
    let id = match &proof {
        Some(Proof::Public { public_research }) => Some(public_research.pin.id.as_str()),
        Some(Proof::Packed { pack, .. }) => Some(pack.id.as_str()),
        _ => None,
    };
    if id != pack {
        return Ok(false);
    }
    if let Some(Proof::Public { public_research }) = proof {
        return public_research.same_grant(goal, reads, stored);
    }
    Ok(stored == reads.map(serde_json::to_string).transpose()?.as_deref())
}

pub async fn uses_public(pool: &SqlitePool, task: &str) -> Result<bool> {
    Ok(jeeves_state::task_evidence::uses_public(pool, task).await?)
}

pub struct Scope {
    pub public: Option<(String, crate::public_research::Procedure)>,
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
            Acceptance::ToolsOk { .. }
                | Acceptance::ReceiptConfirmed { .. }
                | Acceptance::ResearchEvidence
        )
    }) {
        return Err("Evidence-only tasks require acceptance from recorded tools or receipts. A separate file or command check would read outside the task's tool grants".into());
    }
    Ok(())
}

pub async fn save(
    conn: &mut SqliteConnection,
    task: &str,
    instruction: &str,
    reads: Option<&EvidenceReads>,
    acceptance: &str,
    pack: Option<(&Path, &str)>,
    registry: &jeeves_tool_api::ToolRegistry,
) -> Result<()> {
    let checks =
        jeeves_verification::verify::parse_checked(acceptance).map_err(anyhow::Error::msg)?;
    check_acceptance(&checks).map_err(anyhow::Error::msg)?;
    let (proof, grants) = if let Some((home, crate::ID)) = pack {
        let (contract, grants) =
            crate::public_research::Contract::admit(home, instruction, reads, registry)?;
        (
            Proof::Public {
                public_research: contract,
            },
            grants,
        )
    } else {
        let reads = reads.ok_or_else(|| anyhow::anyhow!("Missing exact source grants"))?;
        ensure!(
            !checks
                .iter()
                .any(|c| matches!(c, jeeves_verification::verify::Acceptance::ResearchEvidence)),
            "Research evidence acceptance requires the public research pack"
        );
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
        (proof, reads.clone())
    };
    jeeves_state::task_evidence::save_on(
        conn,
        task,
        &serde_json::to_string(&proof)?,
        &serde_json::to_string(&grants)?,
    )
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
    registry: &jeeves_tool_api::ToolRegistry,
) -> Result<Option<Scope>> {
    let jeeves_state::task_evidence::StoredScope {
        turn,
        task,
        reads: raw,
        bindings: saved,
        legacy,
    } = jeeves_state::task_evidence::stored_scope(pool, run).await?;
    let checked = match (raw, saved) {
        (None, None) if !legacy => return Ok(None),
        (Some(reads), Some(bindings)) => verify(task, &reads, &bindings, home, registry),
        _ => Err(anyhow::anyhow!(
            "Original evidence grant or source binding is missing"
        )),
    };
    let checked = async {
        let scope = checked?;
        ensure!(
            !legacy || scope.public.is_some(),
            "Original public research procedure is missing"
        );
        if let Some((task, bound)) = &scope.public {
            let store =
                jeeves_state::research::ResearchStore::new(pool.clone(), task.clone(), run.into());
            if let Some(raw) = store.load().await? {
                crate::check_snapshot(
                    &raw,
                    &bound.instruction,
                    bound.urls.as_deref(),
                    bound.max_quote_chars,
                )?;
            } else {
                let observed = jeeves_state::task_evidence::fetched_page(pool, run).await?;
                ensure!(
                    !observed,
                    "Original research snapshot is missing after a settled read"
                );
            }
        }
        Ok::<_, anyhow::Error>(scope)
    }
    .await;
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
    task: String,
    raw: &str,
    saved: &str,
    home: &Path,
    registry: &jeeves_tool_api::ToolRegistry,
) -> Result<Scope> {
    let reads = serde_json::from_str(raw)?;
    let (sources, reads, pack_rules) = match serde_json::from_str(saved)? {
        Proof::Public { public_research } => {
            public_research.verify(registry, &reads)?;
            let bound = public_research.bound(home, &reads)?;
            return Ok(Scope {
                reads,
                pack_rules: None,
                public: Some((task, bound)),
            });
        }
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
    jeeves_tool_api::evidence::verify(&sources, &registry.evidence_bindings(&reads)?)?;
    Ok(Scope {
        reads,
        pack_rules,
        public: None,
    })
}

/// A pack's source requirements are measured from settled reads on this Run.
pub async fn verify_delivery(
    pool: &SqlitePool,
    task: &str,
    run: &str,
    home: &Path,
    reply: &str,
) -> Result<()> {
    use anyhow::Context;
    let (raw, saved) = jeeves_state::task_evidence::grants_and_bindings(pool, task).await?;
    let proof: Proof = serde_json::from_str(&saved.context("Missing original evidence binding")?)?;
    if let Proof::Public { public_research } = proof {
        let grants = serde_json::from_str(&raw.context("Missing original public web grants")?)?;
        let bound = public_research.bound(home, &grants)?;
        let stored =
            jeeves_state::research::ResearchStore::new(pool.clone(), task.into(), run.into());
        let state = stored
            .load()
            .await?
            .context("Missing public research evidence")?;
        crate::verify_report(
            &state,
            &bound.instruction,
            bound.urls.as_deref(),
            bound.max_quote_chars,
            reply,
        )?;
        return Ok(());
    }
    let Proof::Packed { pack, .. } = proof else {
        return Ok(());
    };
    let declaration = pack.restore(home)?;
    let reads = declaration.project(&serde_json::from_str(
        &raw.context("Missing original evidence grants")?,
    )?)?;
    let observed = jeeves_state::task_evidence::observed_reads(pool, run).await?;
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
