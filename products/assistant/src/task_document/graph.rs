//! Bind the personal profile's reviewed effect to the existing owner journal and receiver.
use anyhow::{Context, Result, ensure};
use jeeves_exec_hybrid::Hybrid;
use jeeves_kernel::{
    strategy::{StrategyDecision, StrategyInput},
    workflow::{DeliveryGraph, Inbox, Journal, Phase, Run, digest},
};
use jeeves_personal_ops::{MANIFEST, document};
use jeeves_runtime::{
    mode::{Advance, RunContext},
    runtime_engine::RuntimeEngine,
};
use std::collections::BTreeMap;

const PROFILE: &str = include_str!("../../../../profiles/jeeves.toml");

pub(super) fn bind() -> Result<DeliveryGraph> {
    let profile = jeeves_config::profile::ProfileFile::parse(PROFILE)?;
    ensure!(
        profile.permits("hybrid") && profile.selects("personal-ops", "receiver-readback"),
        "Profile does not admit reviewed document delivery"
    );
    Ok(DeliveryGraph {
        binding: digest(&[
            PROFILE,
            MANIFEST,
            jeeves_personal_ops::workflow(profile.effect_workflow(
                document::DELIVER,
                "personal-ops",
                MANIFEST,
            )?)?,
            document::REVISION,
        ]),
        cursor: None,
    })
}

pub(super) async fn drive(
    run: &mut Run,
    journal: &impl Journal,
    inbox: &impl Inbox,
    clock: impl Fn() -> Result<u64>,
) -> Result<()> {
    if matches!(
        run.phase,
        Phase::Ready | Phase::ModelPending | Phase::Denied
    ) {
        return Ok(());
    }
    let expected = bind()?;
    let frozen = serde_json::to_value(run.prepared()?)?;
    let profile = jeeves_config::profile::ProfileFile::parse(PROFILE)?;
    let path = profile.effect_workflow(document::DELIVER, "personal-ops", MANIFEST)?;
    let mode = Hybrid::load(
        jeeves_personal_ops::workflow(path)?,
        &expected.binding,
        BTreeMap::from([("document".into(), frozen.clone())]),
        Box::new(jeeves_exec_workflow::Actions),
    )?;
    let verifier = document::Readback::new(&run.assignment.id, &run.execution_id, run.prepared()?);
    let mut registry = jeeves_config::profile::CapabilityRegistry::default();
    let pack = document::pack();
    let grants = [document::DELIVER, document::READBACK]
        .map(String::from)
        .into_iter()
        .collect();
    registry.register(MANIFEST, pack, &[(document::VERIFIER, &verifier)])?;
    let (binding, verifier) =
        profile.bind(&run.assignment.id, &mode, "hybrid", &registry, &grants)?;
    loop {
        let graph = run
            .graph
            .as_ref()
            .context("Missing personal workflow binding")?;
        ensure!(
            graph.binding == expected.binding,
            "Personal workflow changed since admission"
        );
        let mut input = StrategyInput {
            task_id: run.assignment.id.clone(),
            run_id: run.execution_id.clone(),
            goal: run.assignment.destination.clone(),
            step_seq: graph.cursor.as_ref().map_or(1, |cp| cp.step_seq),
            checkpoint: graph.cursor.clone(),
            verification: None,
            observations: vec![],
            available_packs: vec!["personal-ops".into()],
            approved_operation: None,
            external_input: None,
        };
        if run.phase == Phase::Approved {
            let Advance::Decision(pending) =
                RuntimeEngine::advance(&mode, &mut RunContext::Checkpoint(&input)).await?
            else {
                anyhow::bail!("Missing approval operation")
            };
            let StrategyDecision::AwaitApproval { operation, .. } = *pending else {
                anyhow::bail!("Approved document has no review node")
            };
            ensure!(
                operation.tool == "deliver_document" && operation.input == frozen,
                "Approved preview changed"
            );
            input.approved_operation = Some(operation.fingerprint());
        }
        let Advance::Decision(decision) =
            RuntimeEngine::advance(&mode, &mut RunContext::Checkpoint(&input)).await?
        else {
            anyhow::bail!("Expected a workflow step")
        };
        match *decision {
            StrategyDecision::AwaitApproval { operation, .. } => {
                ensure!(
                    run.phase == Phase::AwaitingApproval
                        && operation.tool == "deliver_document"
                        && operation.input == frozen,
                    "Approval does not match the frozen document"
                );
                return Ok(());
            }
            StrategyDecision::Continue {
                operations,
                checkpoint,
                ..
            } => {
                let [op] = operations.as_slice() else {
                    anyhow::bail!("Expected one document operation")
                };
                ensure!(
                    binding.allowed_tools.contains(&op.tool) && op.input == frozen,
                    "Document input or scope changed"
                );
                run.graph.as_mut().context("Missing graph")?.cursor = Some(checkpoint);
                match (op.tool.as_str(), &run.phase) {
                    ("deliver_document", Phase::Approved) => {
                        run.publish_reviewed(journal, inbox, &clock).await?
                    }
                    ("read_document_receipt", Phase::Dispatched) => {
                        run.reconcile(journal, inbox).await?;
                    }
                    _ => anyhow::bail!("Document phase and declared operation differ"),
                }
            }
            StrategyDecision::VerifyAndFinish { .. } => {
                let Phase::Delivered(receipt) = &run.phase else {
                    anyhow::bail!("Missing receiver receipt")
                };
                let proof = jeeves_kernel::domain::EvidenceRecord {
                    run_id: run.execution_id.clone(),
                    task_id: run.assignment.id.clone(),
                    kind: document::READBACK.into(),
                    source_uri: receipt.operation.clone(),
                    digest: receipt.digest.clone(),
                    verified: !receipt.id.is_empty(),
                };
                ensure!(
                    verifier.verify(&[proof], &[])?.passed,
                    "Receiver evidence does not match the document"
                );
                return Ok(());
            }
            _ => anyhow::bail!("Unsupported personal delivery transition"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jeeves_engine_local::{LocalInbox, copy_document};
    use jeeves_kernel::workflow::{Assignment, Driver, Strategy};
    use jeeves_state::document_journal::Runs;

    #[tokio::test]
    async fn reviewed_bytes_and_a_single_receiver_receipt_survive_reopening() -> Result<()> {
        let home = tempfile::tempdir()?;
        let journal = Runs::open(home.path(), true).await?;
        let inbox = LocalInbox::open(home.path(), true).await?;
        let mut run = journal
            .admit(Assignment {
                id: "review".into(),
                source: "frozen contents".into(),
                destination: "report.md".into(),
                inbox: inbox.id.clone(),
                strategy: Strategy::Copy,
            })
            .await?;
        run.graph = Some(bind()?);
        run.drive(
            &journal,
            &inbox,
            Some(Driver::Deterministic(copy_document)),
            || Ok(1),
        )
        .await?;
        drive(&mut run, &journal, &inbox, || Ok(1)).await?;
        assert_eq!(run.phase, Phase::AwaitingApproval);
        let token = run.prepared()?.digest();
        run.review(&journal, run.revision, &token, true, 2, 60)
            .await?;
        drop(journal);
        let journal = Runs::open(home.path(), false).await?;
        let mut resumed = journal.load("review").await?;
        drive(&mut resumed, &journal, &inbox, || Ok(3)).await?;
        let Phase::Delivered(receipt) = &resumed.phase else {
            anyhow::bail!("Missing receipt")
        };
        let id = receipt.id.clone();
        assert_eq!(
            inbox.read_delivered(resumed.prepared()?, receipt).await?,
            "frozen contents"
        );
        let revision = resumed.revision;
        let mut again = journal.load("review").await?;
        drive(&mut again, &journal, &inbox, || Ok(4)).await?;
        assert_eq!(again.revision, revision);
        assert!(matches!(again.phase,Phase::Delivered(receipt) if receipt.id == id));
        Ok(())
    }
}
