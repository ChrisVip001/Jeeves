#[cfg(test)]
mod tests {
    use anyhow::Result;
    use jeeves_harness::harness::{
        HybridHarness, ReActHarness, WorkflowDefinition, WorkflowHarness, WorkflowNode,
    };
    use jeeves_kernel::domain::{
        AgentDefinition, ArtifactRef, CheckpointEnvelope, EvidenceRecord, Observation, Operation,
        StepKind, StrategyKind, Task,
    };
    use jeeves_kernel::lifecycle::TaskStatus;
    use jeeves_kernel::strategy::{StrategyDecision, VerificationVerdict, VerifierContract};
    use serde_json::json;
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};

    struct MockDispatcher {
        calls: Arc<Mutex<Vec<String>>>,
    }

    impl jeeves_runtime::runtime_engine::ToolDispatcher for MockDispatcher {
        fn dispatch<'a>(
            &'a self,
            op: &'a Operation,
        ) -> Pin<Box<dyn Future<Output = Result<Observation>> + Send + 'a>> {
            Box::pin(async move {
                self.calls.lock().unwrap().push(op.tool.clone());
                let artifacts = if op.tool == "emit_report" {
                    vec![ArtifactRef {
                        run_id: op.run_id.clone(),
                        path: "investment-memo.md".into(),
                        bytes: 128,
                        sha256: Some("abc".into()),
                    }]
                } else {
                    vec![]
                };
                Ok(Observation {
                    operation_id: op.id.clone(),
                    success: true,
                    output_digest: Some(format!("ok:{}", op.tool)),
                    summary: format!("ran {}", op.tool),
                    artifacts,
                })
            })
        }
    }

    struct RequireArtifactVerifier;

    impl VerifierContract for RequireArtifactVerifier {
        fn verify(
            &self,
            _evidence: &[EvidenceRecord],
            artifacts: &[ArtifactRef],
        ) -> Result<VerificationVerdict> {
            let has_memo = artifacts.iter().any(|a| a.path == "investment-memo.md");
            Ok(VerificationVerdict {
                passed: has_memo,
                missing: if has_memo {
                    vec![]
                } else {
                    vec!["investment-memo.md".into()]
                },
                evidence_digests: vec![],
            })
        }
    }

    #[tokio::test]
    async fn runtime_runs_workflow_and_hybrid_with_approval_and_recovery_fences() {
        let dir = tempfile::tempdir().unwrap();
        let pool = jeeves_state::open(&dir.path().join("state.db"))
            .await
            .unwrap();
        let engine = jeeves_runtime::runtime_engine::RuntimeEngine::new(pool.clone());

        let def = AgentDefinition {
            id: "def-invest".into(),
            name: "Investment Analyst".into(),
            strategy: StrategyKind::Hybrid,
            capability_packs: vec!["investment-research".into()],
            policy_profile: "enterprise-restricted".into(),
            system_prompt: "Analyze filings strictly.".into(),
        };
        engine.register_agent(&def, None).await.unwrap();

        let task = Task {
            id: "task-wf-1".into(),
            title: "Deterministic Q3 workflow".into(),
            conversation: None,
            agent_definition_id: Some(def.id.clone()),
            agent_instance_id: None,
            goal_condition: Some("memo written".into()),
            status: TaskStatus::Pending,
            cwd: Some("/tmp".into()),
            budget: Default::default(),
        };
        engine.create_task(&task).await.unwrap();

        let wf = WorkflowHarness::new(WorkflowDefinition {
            id: "q3-memo".into(),
            nodes: vec![
                WorkflowNode {
                    id: "fetch".into(),
                    kind: StepKind::WorkflowNode,
                    tool: "fetch_filing".into(),
                    input: json!({"ticker": "NVDA"}),
                    requires_approval: false,
                },
                WorkflowNode {
                    id: "write".into(),
                    kind: StepKind::WorkflowNode,
                    tool: "emit_report".into(),
                    input: json!({"path": "investment-memo.md"}),
                    requires_approval: true,
                },
            ],
        });

        let calls = Arc::new(Mutex::new(Vec::new()));
        let dispatcher = MockDispatcher {
            calls: calls.clone(),
        };

        let paused = engine
            .run_strategy(
                "task-wf-1",
                "run-wf-1",
                &[],
                &wf,
                &dispatcher,
                Some(&RequireArtifactVerifier),
                10,
            )
            .await
            .unwrap();
        assert!(matches!(
            paused,
            jeeves_runtime::runtime_engine::RunOutcome::AwaitingApproval { .. }
        ));
        assert_eq!(calls.lock().unwrap().as_slice(), ["fetch_filing"]);

        engine.approve_checkpoint("run-wf-1").await.unwrap();
        let done = engine
            .run_strategy(
                "task-wf-1",
                "run-wf-1",
                &[],
                &wf,
                &dispatcher,
                Some(&RequireArtifactVerifier),
                10,
            )
            .await
            .unwrap();
        match done {
            jeeves_runtime::runtime_engine::RunOutcome::Completed { artifacts, .. } => {
                assert_eq!(artifacts.len(), 1);
                assert_eq!(
                    calls.lock().unwrap().as_slice(),
                    ["fetch_filing", "emit_report"]
                );
            }
            other => panic!("expected completed, got {other:?}"),
        }

        let snap = engine.idle_snapshot_async().await.unwrap();
        assert!(snap.idle);

        let hybrid = HybridHarness::new(
            WorkflowDefinition {
                id: "gather".into(),
                nodes: vec![WorkflowNode {
                    id: "collect".into(),
                    kind: StepKind::WorkflowNode,
                    tool: "fetch_filing".into(),
                    input: json!({"ticker": "AAPL"}),
                    requires_approval: false,
                }],
            },
            ReActHarness {
                decide: |inp| {
                    if inp.checkpoint.is_some() {
                        Ok(StrategyDecision::VerifyAndFinish {
                            checkpoint: CheckpointEnvelope {
                                run_id: inp.run_id.clone(),
                                step_seq: inp.step_seq,
                                strategy: StrategyKind::Hybrid,
                                payload: json!({"synthesized": true}),
                                revision: 1,
                            },
                            summary: "synthesized".into(),
                        })
                    } else {
                        Ok(StrategyDecision::Continue {
                            next_step: StepKind::Reasoning,
                            operations: vec![Operation {
                                id: format!("op-react-{}", inp.step_seq),
                                run_id: inp.run_id.clone(),
                                step_seq: inp.step_seq,
                                execution_key: "react-synth".into(),
                                tool: "analyze_valuation".into(),
                                input: json!({"ticker": "AAPL"}),
                                input_digest: "d-react".into(),
                                status: jeeves_kernel::domain::OperationStatus::Intent,
                            }],
                            checkpoint: CheckpointEnvelope {
                                run_id: inp.run_id.clone(),
                                step_seq: inp.step_seq + 1,
                                strategy: StrategyKind::Hybrid,
                                payload: json!({"done": true}),
                                revision: 1,
                            },
                        })
                    }
                },
            },
            WorkflowDefinition {
                id: "publish".into(),
                nodes: vec![WorkflowNode {
                    id: "emit".into(),
                    kind: StepKind::Verification,
                    tool: "emit_report".into(),
                    input: json!({}),
                    requires_approval: false,
                }],
            },
        );
        let h_task = Task {
            id: "task-hybrid-1".into(),
            title: "Hybrid investment memo".into(),
            conversation: None,
            agent_definition_id: Some(def.id),
            agent_instance_id: None,
            goal_condition: None,
            status: TaskStatus::Pending,
            cwd: None,
            budget: Default::default(),
        };
        engine.create_task(&h_task).await.unwrap();
        let h_calls = Arc::new(Mutex::new(Vec::new()));
        let h_done = engine
            .run_strategy(
                "task-hybrid-1",
                "run-hybrid-1",
                &["investment-research".into()],
                &hybrid,
                &MockDispatcher {
                    calls: h_calls.clone(),
                },
                Some(&RequireArtifactVerifier),
                10,
            )
            .await
            .unwrap();
        assert!(matches!(
            h_done,
            jeeves_runtime::runtime_engine::RunOutcome::Completed { .. }
        ));
        assert_eq!(
            h_calls.lock().unwrap().as_slice(),
            ["fetch_filing", "analyze_valuation", "emit_report"]
        );
    }
}
