//! Independent composition root. The only writable receiver is a local review artifact.
use anyhow::{Context, Result, ensure};
use jeeves_config::profile::CapabilityRegistry;
#[cfg(test)]
use jeeves_config::profile::ProfileFile;
use jeeves_exec_autonomous::policy::{Autonomous, Node, dispatch, finish};
use jeeves_exec_hybrid::Hybrid;
use jeeves_exec_workflow::{Actions, Workflow};
use jeeves_kernel::{
    domain::{ArtifactRef, Observation, Operation, StrategyKind, Task},
    lifecycle::TaskStatus,
    strategy::StrategyInput,
    workflow::digest,
};
use jeeves_model::model::LocalProfile;
use jeeves_reconciliation::{self as pack, Review};
use jeeves_runtime::runtime_engine::{Access, RunOutcome, RuntimeEngine, ToolDispatcher};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    future::Future,
    io::Write,
    path::{Path, PathBuf},
    pin::Pin,
};

const OWNER: &str = "local-ledger-operator";

struct LedgerTools {
    home: PathBuf,
    comparison: String,
    route: Option<LocalProfile>,
    lose_receipt: bool,
}

impl LedgerTools {
    fn verified_report(&self) -> Result<String> {
        let body = std::fs::read_to_string(self.home.join("review.json"))?;
        ensure!(
            body == self.comparison,
            "Receiver content differs from the admitted review"
        );
        Ok(body)
    }

    fn report_observation(&self, op: &Operation) -> Result<Observation> {
        ensure!(
            op.tool == pack::DELIVER,
            "Only the local report supports receiver reconciliation"
        );
        let body = self.verified_report()?;
        let proof = pack::report_digest(&body);
        Ok(Observation {
            operation_id: op.id.clone(),
            success: true,
            output_digest: Some(proof.clone()),
            summary: "Receiver confirmed the review artifact".into(),
            artifacts: vec![ArtifactRef {
                run_id: op.run_id.clone(),
                path: "review.json".into(),
                bytes: i64::try_from(body.len())?,
                sha256: Some(proof),
            }],
        })
    }

    async fn perform(&self, op: &Operation) -> Result<Observation> {
        let (summary, hash) = match op.tool.as_str() {
            pack::READ => (
                self.comparison.clone(),
                pack::source_digest(&self.comparison),
            ),
            pack::DELIVER => {
                let mut out = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(self.home.join("review.json"))?;
                out.write_all(self.comparison.as_bytes())?;
                out.sync_all()?;
                ensure!(
                    !self.lose_receipt,
                    "Simulated receiver acknowledgement loss"
                );
                return self.report_observation(op);
            }
            _ => anyhow::bail!("Unregistered tool"),
        };
        Ok(Observation {
            operation_id: op.id.clone(),
            success: true,
            output_digest: Some(hash),
            summary,
            artifacts: vec![],
        })
    }
}

impl ToolDispatcher for LedgerTools {
    fn inspect(&self, owner: &str, op: &Operation) -> Result<Access> {
        ensure!(owner == OWNER, "Policy rejected this caller");
        if op.tool == pack::DELIVER {
            ensure!(
                op.input == json!({"path":"review.json","body":self.comparison}),
                "Delivery content changed"
            );
        } else if op.tool != pack::INVESTIGATE {
            ensure!(op.input == Value::Null, "Policy rejected tool arguments");
        }
        match op.tool.as_str() {
            pack::READ | pack::INVESTIGATE => Ok(Access::ReadOnly),
            pack::DELIVER => Ok(Access::RequiresApproval),
            _ => anyhow::bail!("No grant for the tool"),
        }
    }

    fn agent(&self, op: &Operation) -> Result<jeeves_runtime::mode::AgentInput> {
        ensure!(op.tool == pack::INVESTIGATE, "Unexpected agent operation");
        let (model, settings, output_ceiling) = match &self.route {
            Some(route) => (
                route.resolved.clone(),
                route.settings.clone(),
                route.ceiling.min(384),
            ),
            None => {
                let mock = jeeves_model::mock::Mock::new(vec![jeeves_model::mock::Mock::text(
                    "Scripted investigation: discrepancies require manual review; cause is not established.",
                )]);
                let model = jeeves_model::Resolved {
                    provider_id: "fixture".into(),
                    model: "fixture".into(),
                    small_model: "fixture".into(),
                    vision: false,
                    context_window: 32768,
                    client: std::sync::Arc::new(mock),
                };
                (
                    model,
                    jeeves_config::Settings {
                        home: self.home.clone(),
                        ..Default::default()
                    },
                    384,
                )
            }
        };
        Ok(jeeves_runtime::mode::AgentInput {
            model,
            settings,
            output_ceiling,
            message: self.comparison.clone(),
            tools: Default::default(),
        })
    }

    fn agent_observation(&self, op: &Operation, reply: String) -> Result<Observation> {
        ensure!(op.tool == pack::INVESTIGATE, "Wrong agent operation");
        Ok(Observation {
            operation_id: op.id.clone(),
            success: true,
            output_digest: Some(pack::investigation_digest(&self.comparison, &reply)),
            summary: reply,
            artifacts: vec![],
        })
    }

    fn dispatch<'a>(
        &'a self,
        operation: &'a Operation,
    ) -> Pin<Box<dyn Future<Output = Result<Observation>> + Send + 'a>> {
        Box::pin(self.perform(operation))
    }
}

fn node(tool: &str) -> Node {
    Node {
        id: tool.into(),
        tool: tool.into(),
        input: Value::Null,
    }
}

fn binding<'a>(
    base: &std::path::Path,
    strategy: &dyn jeeves_runtime::mode::ExecutionMode,
    verifier: &'a pack::ReviewVerifier,
) -> Result<(
    jeeves_kernel::strategy::RunBinding,
    jeeves_config::profile::VerifierGroup<'a>,
)> {
    let toolset: std::collections::BTreeSet<_> = pack::pack().allowed_tools.into_iter().collect();
    let mut registry = CapabilityRegistry::default();
    registry.register(pack::MANIFEST, pack::pack(), &[("ledger-review", verifier)])?;
    let profile = jeeves_config::profile::LoadedProfile::load(
        base,
        "reconciliation",
        include_str!("../../../profiles/reconciliation.toml"),
    )?
    .profile;
    profile.bind(OWNER, strategy, strategy.id(), &registry, &toolset)
}

fn assemble(
    mode: &str,
    binding: &str,
    comparison: &str,
) -> Result<Box<dyn jeeves_runtime::mode::ExecutionMode>> {
    let delivery = Node {
        input: json!({"path":"review.json","body":comparison}),
        ..node(pack::DELIVER)
    };
    let bindings = BTreeMap::from([("report".into(), delivery.input.clone())]);
    Ok(match mode {
        "workflow" => Box::new(Workflow::load(pack::WORKFLOW, binding, bindings)?),
        "autonomous" => Box::new(Autonomous::new(binding, move |s: &StrategyInput| {
            let n = match s.observations.len() {
                0 => pack::READ,
                1 => {
                    let review: Review = serde_json::from_str(&s.observations[0].summary)?;
                    if review.differences.is_empty() {
                        pack::DELIVER
                    } else {
                        pack::INVESTIGATE
                    }
                }
                _ if !s.observations.iter().any(|o| !o.artifacts.is_empty()) => pack::DELIVER,
                _ => {
                    return Ok(finish(
                        s,
                        StrategyKind::ReAct,
                        "Autonomous reconciliation verified",
                    ));
                }
            };
            let chosen = if n == pack::DELIVER {
                delivery.clone()
            } else {
                node(n)
            };
            if n == pack::INVESTIGATE {
                let graph = jeeves_kernel::graph::BoundGraph::load(
                    pack::HYBRID,
                    StrategyKind::Hybrid,
                    "agent-contract",
                    BTreeMap::from([("report".into(), delivery.input.clone())]),
                )?;
                return Ok(jeeves_kernel::graph::operation(
                    s,
                    StrategyKind::ReAct,
                    &chosen.id,
                    n,
                    serde_json::to_value(graph.agent_contract("investigate")?)?,
                    "investigated",
                    jeeves_kernel::domain::StepKind::Reasoning,
                ));
            }
            Ok(dispatch(s, StrategyKind::ReAct, &chosen, Value::Null))
        })),
        "hybrid" => Box::new(Hybrid::load(
            pack::HYBRID,
            binding,
            bindings,
            Box::new(Actions),
        )?),
        _ => anyhow::bail!("Mode must be workflow, hybrid, or autonomous"),
    })
}

fn read_ledger(path: &str) -> Result<BTreeMap<String, i64>> {
    serde_json::from_str(&std::fs::read_to_string(path)?)
        .context("Expected JSON reference-to-cents mapping")
}

async fn run(args: &[String]) -> Result<()> {
    let [home, action, ..] = args else {
        anyhow::bail!(
            "Usage: jeeves-reconciliation-agent HOME submit|drive RUN MODE EXPECTED.json OBSERVED.json [MODEL_PROFILE]; or HOME approve RUN REVISION FINGERPRINT"
        );
    };
    let base = Path::new(home);
    let runtime = RuntimeEngine::open(base).await?;
    match (action.as_str(), &args[2..]) {
        ("approve", [run, revision, fingerprint]) => {
            runtime
                .decide(OWNER, run, revision.parse()?, fingerprint, true)
                .await?
        }
        ("pause", [run]) => runtime.pause(OWNER, run).await?,
        ("cancel", [run]) => runtime.cancel(OWNER, run).await?,
        ("resume", [run]) => runtime.resume(OWNER, run).await?,
        ("events", [run]) => {
            for event in runtime.events(OWNER, run, 0).await?.0 {
                println!(
                    "{}",
                    json!({"kind":event.kind,"seq":event.sequence,"detail":event.detail})
                );
            }
        }
        ("submit" | "drive" | "admit" | "step", [run, mode, expected, observed, trailing @ ..])
            if trailing.len() <= 1 =>
        {
            let review = Review::compare(&read_ledger(expected)?, &read_ledger(observed)?);
            let route = trailing
                .first()
                .map(|p| LocalProfile::open(base, p, "reconciliation-v1"))
                .transpose()?;
            let comparison = review.encoded()?;
            let bound = digest(&[
                "reconciliation-v1",
                &comparison,
                route.as_ref().map_or("fixture", |r| r.route.as_str()),
            ]);
            let strategy = assemble(mode, &bound, &comparison)?;
            let verifier = pack::ReviewVerifier::new(
                &review,
                mode != "workflow" && !review.differences.is_empty(),
            )?;
            let (binding, verifier) = binding(base, &*strategy, &verifier)?;
            if action == "submit" || action == "admit" {
                runtime
                    .submit(
                        &Task {
                            id: run.clone(),
                            title: "Review ledgers".into(),
                            conversation: None,
                            goal_condition: None,
                            status: TaskStatus::Pending,
                            cwd: Some(home.clone()),
                            budget: Default::default(),
                        },
                        run,
                        binding,
                    )
                    .await?;
            } else {
                runtime.validate_binding(OWNER, run, &binding).await?;
            }
            if action == "admit" {
                return Ok(());
            }
            let tools = LedgerTools {
                home: base.to_path_buf(),
                comparison,
                route,
                lose_receipt: false,
            };
            let caps = [pack::pack()];
            let result = if action == "step" {
                runtime
                    .advance_once(OWNER, run, &*strategy, &tools, &verifier, &caps)
                    .await?
            } else {
                runtime
                    .drive(OWNER, run, &*strategy, &tools, &verifier, &caps)
                    .await?
            };
            println!("{}", serde_json::to_string(&result)?);
        }
        ("reconcile", [run, mode, expected, observed, fingerprint, trailing @ ..])
            if trailing.len() <= 1 =>
        {
            let review = Review::compare(&read_ledger(expected)?, &read_ledger(observed)?);
            let route = trailing
                .first()
                .map(|p| LocalProfile::open(base, p, "reconciliation-v1"))
                .transpose()?;
            let comparison = review.encoded()?;
            let bound = digest(&[
                "reconciliation-v1",
                &comparison,
                route.as_ref().map_or("fixture", |r| r.route.as_str()),
            ]);
            let strategy = assemble(mode, &bound, &comparison)?;
            let verifier = pack::ReviewVerifier::new(
                &review,
                mode != "workflow" && !review.differences.is_empty(),
            )?;
            let (binding, verifier) = binding(base, &*strategy, &verifier)?;
            runtime.validate_binding(OWNER, run, &binding).await?;
            let tools = LedgerTools {
                home: base.to_path_buf(),
                comparison,
                route,
                lose_receipt: false,
            };
            let RunOutcome::UncertainOperation { operation, .. } = runtime
                .drive(OWNER, run, &*strategy, &tools, &verifier, &[pack::pack()])
                .await?
            else {
                anyhow::bail!("No uncertain operation to reconcile")
            };
            runtime
                .reconcile(
                    OWNER,
                    run,
                    fingerprint,
                    &tools.report_observation(&operation)?,
                    "Read back and matched exact bytes at the local receiver",
                )
                .await?;
            println!(
                "{}",
                serde_json::to_string(
                    &runtime
                        .drive(OWNER, run, &*strategy, &tools, &verifier, &[pack::pack()])
                        .await?
                )?
            );
        }
        _ => anyhow::bail!("Unsupported command or missing arguments"),
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    run(&std::env::args().skip(1).collect::<Vec<_>>()).await
}

#[cfg(test)]
mod tests {
    mod gates;
    use super::*;
    use jeeves_kernel::strategy::{ModeIdentity, VerifierContract};

    fn task() -> Task {
        Task {
            id: "task".into(),
            title: "Review sample ledgers".into(),
            conversation: None,
            goal_condition: None,
            status: TaskStatus::Pending,
            cwd: None,
            budget: Default::default(),
        }
    }

    fn review(different: bool) -> Review {
        Review::compare(
            &BTreeMap::from([("fixture-A".into(), 100)]),
            &BTreeMap::from([("fixture-A".into(), if different { 105 } else { 100 })]),
        )
    }

    use jeeves_config::profile::Profile;

    fn profile(kind: StrategyKind) -> Profile {
        Profile {
            id: "reference-profile".into(),
            version: "1".into(),
            strategy: kind,
            packs: BTreeMap::from([("reconciliation".into(), "1".into())]),
            tools: pack::pack().allowed_tools.into_iter().collect(),
            max_steps: 6,
        }
    }

    #[tokio::test]
    async fn independent_host_runs_all_modes_and_preserves_evidence_across_reopen() {
        for (mode, different) in [
            ("workflow", false),
            ("hybrid", false),
            ("hybrid", true),
            ("autonomous", true),
        ] {
            let temp = tempfile::tempdir().unwrap();
            let review = review(different);
            let comparison = review.encoded().unwrap();
            let strategy = assemble(mode, "fixture", &comparison).unwrap();
            let verifier = pack::ReviewVerifier::new(&review, different).unwrap();
            let profile = profile(strategy.kind());
            let binding = profile
                .bind(
                    OWNER,
                    &*strategy,
                    &[pack::pack()],
                    &profile.tools,
                    &verifier,
                )
                .unwrap();
            let tools = LedgerTools {
                home: temp.path().into(),
                comparison,
                route: None,
                lose_receipt: false,
            };
            let engine = RuntimeEngine::open(temp.path()).await.unwrap();
            engine.submit(&task(), "run", binding).await.unwrap();
            assert!(
                RuntimeEngine::open(temp.path()).await.is_err(),
                "Runtime has single database ownership"
            );
            engine.pause(OWNER, "run").await.unwrap();
            assert!(matches!(
                engine
                    .drive(OWNER, "run", &*strategy, &tools, &verifier, &[pack::pack()])
                    .await
                    .unwrap(),
                RunOutcome::Paused { .. }
            ));
            engine.resume(OWNER, "run").await.unwrap();
            let RunOutcome::AwaitingApproval { request } = engine
                .drive(OWNER, "run", &*strategy, &tools, &verifier, &[pack::pack()])
                .await
                .unwrap()
            else {
                panic!("expected a durable approval boundary for {mode}");
            };
            assert!(request.operation.input.get("body").is_some());
            assert!(!temp.path().join("review.json").exists());
            drop(engine);

            let engine = RuntimeEngine::open(temp.path()).await.unwrap();
            assert!(
                engine
                    .decide(
                        "another-owner",
                        "run",
                        request.revision,
                        &request.fingerprint,
                        true
                    )
                    .await
                    .is_err()
            );
            assert!(
                engine
                    .decide(
                        OWNER,
                        "run",
                        request.revision + 1,
                        &request.fingerprint,
                        true
                    )
                    .await
                    .is_err()
            );
            engine
                .decide(OWNER, "run", request.revision, &request.fingerprint, true)
                .await
                .unwrap();
            assert!(
                engine
                    .decide(OWNER, "run", request.revision, &request.fingerprint, true)
                    .await
                    .is_err()
            );
            let outcome = engine
                .drive(OWNER, "run", &*strategy, &tools, &verifier, &[pack::pack()])
                .await
                .unwrap();
            assert!(
                matches!(outcome, RunOutcome::Completed { .. }),
                "{outcome:?}"
            );
            assert!(matches!(
                engine
                    .drive(OWNER, "run", &*strategy, &tools, &verifier, &[pack::pack()])
                    .await
                    .unwrap(),
                RunOutcome::Completed { .. }
            ));
            assert_eq!(
                engine.task_status(OWNER, "run").await.unwrap(),
                TaskStatus::Done
            );
            let events = engine.events(OWNER, "run", 0).await.unwrap().0;
            assert_eq!(
                events
                    .iter()
                    .filter(|e| e.kind == "operation_started")
                    .count(),
                if different { 3 } else { 2 }
            );
            assert_eq!(
                events
                    .iter()
                    .filter(|e| e.kind == "strategy_verified")
                    .count(),
                1
            );
        }
    }

    #[tokio::test]
    async fn ambiguous_receiver_result_is_read_back_without_replaying_the_write() {
        let temp = tempfile::tempdir().unwrap();
        let review = review(true);
        let comparison = review.encoded().unwrap();
        let strategy = assemble("hybrid", "fixture", &comparison).unwrap();
        let verifier = pack::ReviewVerifier::new(&review, true).unwrap();
        let profile = profile(strategy.kind());
        let binding = profile
            .bind(
                OWNER,
                &*strategy,
                &[pack::pack()],
                &profile.tools,
                &verifier,
            )
            .unwrap();
        let tools = LedgerTools {
            home: temp.path().into(),
            comparison,
            route: None,
            lose_receipt: true,
        };
        let engine = RuntimeEngine::open(temp.path()).await.unwrap();
        engine.submit(&task(), "run", binding).await.unwrap();
        let RunOutcome::AwaitingApproval { request } = engine
            .drive(OWNER, "run", &*strategy, &tools, &verifier, &[pack::pack()])
            .await
            .unwrap()
        else {
            panic!()
        };
        engine
            .decide(OWNER, "run", request.revision, &request.fingerprint, true)
            .await
            .unwrap();
        let RunOutcome::UncertainOperation { operation, .. } = engine
            .drive(OWNER, "run", &*strategy, &tools, &verifier, &[pack::pack()])
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(
            std::fs::read_to_string(temp.path().join("review.json")).unwrap(),
            tools.comparison
        );
        drop(engine);

        let engine = RuntimeEngine::open(temp.path()).await.unwrap();
        assert!(matches!(
            engine
                .drive(OWNER, "run", &*strategy, &tools, &verifier, &[pack::pack()])
                .await
                .unwrap(),
            RunOutcome::UncertainOperation { .. }
        ));
        let observation = tools.report_observation(&operation).unwrap();
        assert!(
            engine
                .reconcile(OWNER, "run", "wrong-operation", &observation, "readback")
                .await
                .is_err()
        );
        engine
            .reconcile(
                OWNER,
                "run",
                &operation.fingerprint(),
                &observation,
                "readback matches",
            )
            .await
            .unwrap();
        assert!(matches!(
            engine
                .drive(OWNER, "run", &*strategy, &tools, &verifier, &[pack::pack()])
                .await
                .unwrap(),
            RunOutcome::Completed { .. }
        ));
        let events = engine.events(OWNER, "run", 0).await.unwrap().0;
        assert_eq!(
            events
                .iter()
                .filter(
                    |e| e.kind == "operation_started" && e.detail.as_deref() == Some(&operation.id)
                )
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn cancellation_survives_restart_and_invalidates_the_pending_approval() {
        let temp = tempfile::tempdir().unwrap();
        let review = review(false);
        let comparison = review.encoded().unwrap();
        let strategy = assemble("workflow", "fixture", &comparison).unwrap();
        let verifier = pack::ReviewVerifier::new(&review, false).unwrap();
        let profile = profile(strategy.kind());
        let binding = profile
            .bind(
                OWNER,
                &*strategy,
                &[pack::pack()],
                &profile.tools,
                &verifier,
            )
            .unwrap();
        let tools = LedgerTools {
            home: temp.path().into(),
            comparison,
            route: None,
            lose_receipt: false,
        };
        let engine = RuntimeEngine::open(temp.path()).await.unwrap();
        engine.submit(&task(), "run", binding).await.unwrap();
        let RunOutcome::AwaitingApproval { request } = engine
            .drive(OWNER, "run", &*strategy, &tools, &verifier, &[pack::pack()])
            .await
            .unwrap()
        else {
            panic!("expected pending approval")
        };
        engine.cancel(OWNER, "run").await.unwrap();
        drop(engine);
        let engine = RuntimeEngine::open(temp.path()).await.unwrap();
        assert!(
            engine
                .decide(OWNER, "run", request.revision, &request.fingerprint, true)
                .await
                .is_err()
        );
        assert!(matches!(
            engine
                .drive(OWNER, "run", &*strategy, &tools, &verifier, &[pack::pack()])
                .await
                .unwrap(),
            RunOutcome::Cancelled
        ));
        assert!(!temp.path().join("review.json").exists());
    }

    struct RefusingVerifier;
    impl VerifierContract for RefusingVerifier {
        fn revision(&self) -> &str {
            "refuse-v1"
        }
        fn verify(
            &self,
            _: &[jeeves_kernel::domain::EvidenceRecord],
            _: &[ArtifactRef],
        ) -> Result<jeeves_kernel::strategy::VerificationVerdict> {
            Ok(jeeves_kernel::strategy::VerificationVerdict {
                passed: false,
                missing: vec!["independent confirmation".into()],
                evidence_digests: vec![],
            })
        }
    }

    #[tokio::test]
    async fn policy_and_verification_cannot_be_swapped_or_bypassed() {
        let temp = tempfile::tempdir().unwrap();
        let strategy = Autonomous::new("no-tools-v1", |s: &StrategyInput| {
            Ok(finish(s, StrategyKind::ReAct, "model claims success"))
        });
        let profile = profile(strategy.kind());
        let binding = profile
            .bind(
                OWNER,
                &strategy,
                &[pack::pack()],
                &Default::default(),
                &RefusingVerifier,
            )
            .unwrap();
        assert!(
            binding.allowed_tools.is_empty(),
            "Profile does not grant tools"
        );
        let engine = RuntimeEngine::open(temp.path()).await.unwrap();
        engine.submit(&task(), "run", binding).await.unwrap();
        let tools = LedgerTools {
            home: temp.path().into(),
            comparison: "{}".into(),
            route: None,
            lose_receipt: false,
        };
        let switched = Autonomous::new("no-tools-v2", |s: &StrategyInput| {
            Ok(finish(s, StrategyKind::ReAct, "changed strategy"))
        });
        assert!(
            engine
                .drive(
                    OWNER,
                    "run",
                    &switched,
                    &tools,
                    &RefusingVerifier,
                    &[pack::pack()]
                )
                .await
                .is_err()
        );
        assert!(
            engine
                .drive(
                    OWNER,
                    "run",
                    &strategy,
                    &tools,
                    &pack::ReviewVerifier::new(&review(false), false).unwrap(),
                    &[pack::pack()]
                )
                .await
                .is_err()
        );
        assert!(matches!(
            engine
                .drive(
                    OWNER,
                    "run",
                    &strategy,
                    &tools,
                    &RefusingVerifier,
                    &[pack::pack()]
                )
                .await
                .unwrap(),
            RunOutcome::NeedsAttention { .. }
        ));
        assert_eq!(
            engine.task_status(OWNER, "run").await.unwrap(),
            TaskStatus::NeedsAttention
        );
    }
}
