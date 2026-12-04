//! Bind the personal profile's reviewed effect to the existing owner journal and receiver.
use anyhow::{Context, Result, ensure};
use jeeves_exec_hybrid::Hybrid;
use jeeves_kernel::{
    strategy::{StrategyDecision, StrategyInput, VerifierContract},
    workflow::{DeliveryGraph, Inbox, Journal, Phase, Run, digest},
};
use jeeves_personal_ops::{MANIFEST, document};
use jeeves_runtime::{
    mode::{Advance, RunContext},
    runtime_engine::RuntimeEngine,
};
use std::collections::BTreeMap;

use jeeves_config::profile::LoadedProfile;

pub(super) fn bind(loaded: &LoadedProfile) -> Result<DeliveryGraph> {
    let profile = &loaded.profile;
    ensure!(
        loaded.permission.write
            && profile.permits("hybrid")
            && profile.selects("personal-ops", "receiver-readback"),
        "Profile does not admit reviewed document delivery"
    );
    let manifest = loaded.manifest(MANIFEST)?;
    Ok(DeliveryGraph {
        binding: digest(&[
            &loaded.revision,
            &manifest,
            &loaded.graph(
                "personal-ops",
                &manifest,
                document::DELIVER,
                jeeves_personal_ops::workflow,
            )?,
            document::REVISION,
        ]),
        cursor: None,
    })
}

pub(super) async fn drive(
    loaded: &LoadedProfile,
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
    let expected = bind(loaded)?;
    let frozen = serde_json::to_value(run.prepared()?)?;
    let manifest = loaded.manifest(MANIFEST)?;
    let data = loaded.graph(
        "personal-ops",
        &manifest,
        document::DELIVER,
        jeeves_personal_ops::workflow,
    )?;
    let mode = Hybrid::load(
        &data,
        &expected.binding,
        BTreeMap::from([("document".into(), frozen.clone())]),
        Box::new(jeeves_exec_workflow::Actions),
    )?;
    let verifier = document::Readback::new(&run.assignment.id, &run.execution_id, run.prepared()?);
    let mut registry = jeeves_config::profile::CapabilityRegistry::default();
    let task_id = run.assignment.id.clone();
    let run_id = run.execution_id.clone();
    let evidence = jeeves_verify::records::Records {
        task: &task_id,
        run: &run_id,
        goal: false,
    };
    let goal = jeeves_verify::records::Records {
        goal: true,
        ..evidence
    };
    registry.register_shared("goal", &goal)?;
    registry.register_shared("evidence", &evidence)?;
    let pack = document::pack();
    let grants = [document::DELIVER, document::READBACK]
        .map(String::from)
        .into_iter()
        .collect();
    registry.register(&manifest, pack, &[(document::VERIFIER, &verifier)])?;
    let (binding, verifier) = jeeves_config::profile::ProfileFile::parse(&loaded.source)?
        .for_capability(
            "personal-ops",
            &jeeves_config::profile::Manifest::parse(&manifest)?,
        )?
        .bind(&run.assignment.id, &mode, "hybrid", &registry, &grants)?;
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
                let mut proofs = vec![proof];
                if document::Readback::new(&task_id, &run_id, run.prepared()?)
                    .verify(&proofs, &[])?
                    .passed
                {
                    let mut goal_proof = proofs[0].clone();
                    goal_proof.kind = "goal".into();
                    proofs.push(goal_proof);
                }
                ensure!(
                    verifier.verify(&proofs, &[])?.passed,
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
        let loaded = LoadedProfile::personal(home.path())?;
        run.graph = Some(bind(&loaded)?);
        run.drive(
            &journal,
            &inbox,
            Some(Driver::Deterministic(copy_document)),
            || Ok(1),
        )
        .await?;
        drive(&loaded, &mut run, &journal, &inbox, || Ok(1)).await?;
        assert_eq!(run.phase, Phase::AwaitingApproval);
        let token = run.prepared()?.digest();
        run.review(&journal, run.revision, &token, true, 2, 60)
            .await?;
        drop(journal);
        let journal = Runs::open(home.path(), false).await?;
        let mut resumed = journal.load("review").await?;
        drive(&loaded, &mut resumed, &journal, &inbox, || Ok(3)).await?;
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
        drive(&loaded, &mut again, &journal, &inbox, || Ok(4)).await?;
        assert_eq!(again.revision, revision);
        assert!(matches!(again.phase,Phase::Delivered(receipt) if receipt.id == id));
        Ok(())
    }
}
