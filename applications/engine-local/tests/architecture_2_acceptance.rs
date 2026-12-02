//! Architecture 2.0 Six Acceptance Scenarios.
//! Exercises standalone Engine SDK, second strategy (`Workflow`), owner-installed capability pack,
//! mixed deterministic+autonomous (`Hybrid`), crash recovery + `PrepareDrain`, and enterprise `ApprovalGrant` / `Delivery` isolation.

#![cfg(feature = "react")]

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use jeeves_engine_local::sdk::{
    EngineSdk, HybridHarness, ReActHarness, RunOutcome, ToolDispatcher, WorkflowDefinition,
    WorkflowHarness, WorkflowNode,
};
use jeeves_kernel::domain::{
    AgentDefinition, AgentInstance, AgentInstanceStatus, ArtifactRef, CheckpointEnvelope,
    EvidenceRecord, Observation, Operation, OperationStatus, StepKind, StrategyKind, Task,
};
use jeeves_kernel::lifecycle::TaskStatus;
use jeeves_kernel::strategy::{StrategyDecision, VerificationVerdict, VerifierContract};
use jeeves_state::grants::{Grant, GrantRequest, Grants};
use jeeves_state::{Deliveries, NewDelivery};
use serde_json::json;

struct ScriptedTools {
    log: Arc<Mutex<Vec<String>>>,
}

impl ToolDispatcher for ScriptedTools {
    fn dispatch<'a>(
        &'a self,
        op: &'a Operation,
    ) -> Pin<Box<dyn Future<Output = Result<Observation>> + Send + 'a>> {
        Box::pin(async move {
            self.log.lock().unwrap().push(op.tool.clone());
            let artifacts = if op.tool == "write_report" {
                vec![ArtifactRef {
                    run_id: op.run_id.clone(),
                    path: "memo.md".into(),
                    bytes: 256,
                    sha256: Some("sha256-memo".into()),
                }]
            } else {
                vec![]
            };
            Ok(Observation {
                operation_id: op.id.clone(),
                success: true,
                output_digest: Some(format!("digest:{}", op.tool)),
                summary: format!("executed {}", op.tool),
                artifacts,
            })
        })
    }
}

struct StrictMemoVerifier;

impl VerifierContract for StrictMemoVerifier {
    fn verify(
        &self,
        evidence: &[EvidenceRecord],
        artifacts: &[ArtifactRef],
    ) -> Result<VerificationVerdict> {
        let ok_art = artifacts.iter().any(|a| a.path == "memo.md");
        let ok_ev = !evidence.is_empty() && evidence.iter().all(|e| e.verified);
        let mut missing = Vec::new();
        if !ok_art {
            missing.push("memo.md".into());
        }
        if !ok_ev {
            missing.push("verified evidence".into());
        }
        Ok(VerificationVerdict {
            passed: ok_art && ok_ev,
            missing,
            evidence_digests: evidence.iter().map(|e| e.digest.clone()).collect(),
        })
    }
}

/// Scenario 1 & 2: Standalone Engine runs a conversation-less Task via the second strategy (`Workflow`).
#[tokio::test]
async fn scenario_1_and_2_standalone_engine_executes_workflow_without_assistant() {
    let dir = tempfile::tempdir().unwrap();
    let sdk = EngineSdk::open(dir.path()).await.unwrap();

    let def = AgentDefinition {
        id: "def-wf".into(),
        name: "Workflow Runner".into(),
        strategy: StrategyKind::Workflow,
        capability_packs: vec!["reviewed-document".into()],
        policy_profile: "standard".into(),
        system_prompt: String::new(),
    };
    let inst = AgentInstance {
        id: "inst-standalone".into(),
        definition_id: def.id.clone(),
        tenant_id: "local".into(),
        workspace_root: Some(dir.path().display().to_string()),
        status: AgentInstanceStatus::Active,
    };
    sdk.register_agent(&def, Some(&inst)).await.unwrap();

    let task = Task {
        id: "task-standalone-wf".into(),
        title: "Generate compliance summary".into(),
        conversation: None,
        agent_definition_id: Some(def.id),
        agent_instance_id: Some(inst.id),
        goal_condition: Some("memo.md verified".into()),
        status: TaskStatus::Pending,
        cwd: Some(dir.path().display().to_string()),
        budget: Default::default(),
    };
    sdk.create_task(&task).await.unwrap();

    let wf = WorkflowHarness::new(WorkflowDefinition {
        id: "compliance-wf".into(),
        nodes: vec![
            WorkflowNode {
                id: "read".into(),
                kind: StepKind::WorkflowNode,
                tool: "read_source".into(),
                input: json!({"path": "input.txt"}),
                requires_approval: false,
            },
            WorkflowNode {
                id: "emit".into(),
                kind: StepKind::WorkflowNode,
                tool: "write_report".into(),
                input: json!({"path": "memo.md"}),
                requires_approval: false,
            },
        ],
    });
    let log = Arc::new(Mutex::new(Vec::new()));
    let outcome = sdk
        .run(
            &task.id,
            "run-standalone-1",
            &[],
            &wf,
            &ScriptedTools { log: log.clone() },
            Some(&StrictMemoVerifier),
            8,
        )
        .await
        .unwrap();

    match outcome {
        RunOutcome::Completed {
            steps_executed,
            artifacts,
            ..
        } => {
            assert_eq!(steps_executed, 2);
            assert_eq!(artifacts.len(), 1);
            assert_eq!(
                log.lock().unwrap().as_slice(),
                ["read_source", "write_report"]
            );
        }
        other => panic!("expected Completed, got {other:?}"),
    }
}

/// Scenario 3: Adding an owner-installed capability pack works via unified registry without touching kernel.
#[tokio::test]
async fn scenario_3_owner_installed_capability_pack_resolves_without_kernel_changes() {
    let dir = tempfile::tempdir().unwrap();
    let sdk = EngineSdk::open(dir.path()).await.unwrap();
    std::fs::create_dir_all(dir.path().join("capability-packs")).unwrap();
    std::fs::write(
        dir.path().join("capability-packs/custom-pack.json"),
        r#"{
          "active": "1.0.0",
          "releases": {
            "1.0.0": {
              "rules": "Read the primary source before computing metrics.",
              "sources": {
                "primary": {"tool": "fetch_url", "arguments": {"url": "https://sec.example/10q"}},
                "calc": {"tool": "calculator", "arguments": {"expr": "1+1"}}
              }
            }
          }
        }"#,
    )
    .unwrap();

    let packs = sdk.capability_packs().unwrap();
    assert_eq!(packs.len(), 3);
    assert!(packs.iter().any(|p| p.id == "public-research"));
    assert!(packs.iter().any(|p| p.id == "reviewed-document"));

    let resolved = sdk.resolve_pack("custom-pack").unwrap();
    assert_eq!(resolved.default_strategy, StrategyKind::Hybrid);
    assert!(resolved.allowed_tools.iter().any(|t| t == "calculator"));
    assert!(resolved.allowed_tools.iter().any(|t| t == "fetch_url"));
}

/// Scenario 4: Mixed deterministic workflow + autonomous reasoning (`Hybrid`) executes in one Run.
#[tokio::test]
async fn scenario_4_hybrid_combines_deterministic_workflow_and_autonomous_step() {
    let dir = tempfile::tempdir().unwrap();
    let sdk = EngineSdk::open(dir.path()).await.unwrap();

    let task = Task {
        id: "task-hybrid".into(),
        title: "NVDA Q3 investment research memo".into(),
        conversation: None,
        agent_definition_id: None,
        agent_instance_id: None,
        goal_condition: None,
        status: TaskStatus::Pending,
        cwd: None,
        budget: Default::default(),
    };
    sdk.create_task(&task).await.unwrap();

    let hybrid = HybridHarness::new(
        WorkflowDefinition {
            id: "ingest-filings".into(),
            nodes: vec![WorkflowNode {
                id: "fetch_10q".into(),
                kind: StepKind::WorkflowNode,
                tool: "fetch_url".into(),
                input: json!({"url": "https://sec.example/nvda-10q"}),
                requires_approval: false,
            }],
        },
        ReActHarness {
            decide: |input| {
                if input.checkpoint.is_some() {
                    Ok(StrategyDecision::VerifyAndFinish {
                        checkpoint: CheckpointEnvelope {
                            run_id: input.run_id.clone(),
                            step_seq: input.step_seq,
                            strategy: StrategyKind::Hybrid,
                            payload: json!({"analysisComplete": true}),
                            revision: 1,
                        },
                        summary: "autonomous valuation complete".into(),
                    })
                } else {
                    Ok(StrategyDecision::Continue {
                        next_step: StepKind::Reasoning,
                        operations: vec![Operation {
                            id: format!("op-auto-{}", input.step_seq),
                            run_id: input.run_id.clone(),
                            step_seq: input.step_seq,
                            execution_key: "calc-margins".into(),
                            tool: "calculator".into(),
                            input: json!({"expr": "18.5 / 35.1"}),
                            input_digest: "d-calc".into(),
                            status: OperationStatus::Intent,
                        }],
                        checkpoint: CheckpointEnvelope {
                            run_id: input.run_id.clone(),
                            step_seq: input.step_seq + 1,
                            strategy: StrategyKind::Hybrid,
                            payload: json!({"calculated": true}),
                            revision: 1,
                        },
                    })
                }
            },
        },
        WorkflowDefinition {
            id: "publish-memo".into(),
            nodes: vec![WorkflowNode {
                id: "emit".into(),
                kind: StepKind::Verification,
                tool: "write_report".into(),
                input: json!({"path": "memo.md"}),
                requires_approval: false,
            }],
        },
    );

    let log = Arc::new(Mutex::new(Vec::new()));
    let outcome = sdk
        .run(
            &task.id,
            "run-hybrid",
            &["custom-pack".into()],
            &hybrid,
            &ScriptedTools { log: log.clone() },
            Some(&StrictMemoVerifier),
            12,
        )
        .await
        .unwrap();

    assert!(matches!(outcome, RunOutcome::Completed { .. }));
    assert_eq!(
        log.lock().unwrap().as_slice(),
        ["fetch_url", "calculator", "write_report"]
    );
}

/// Scenario 5: Crash recovery blocks blind replay of unsettled intent and enforces monotonic PrepareDrain.
#[tokio::test]
async fn scenario_5_recovery_fence_and_drain_epoch_contract() {
    let dir = tempfile::tempdir().unwrap();
    let sdk = EngineSdk::open(dir.path()).await.unwrap();

    let task = Task {
        id: "task-recover".into(),
        title: "Crash recovery check".into(),
        conversation: None,
        agent_definition_id: None,
        agent_instance_id: None,
        goal_condition: None,
        status: TaskStatus::Pending,
        cwd: None,
        budget: Default::default(),
    };
    sdk.create_task(&task).await.unwrap();

    sqlx::query(
        "INSERT INTO task_runs (id, task_id, status, executor, strategy) VALUES ('run-crashed', 'task-recover', 'running', 'workflow', 'workflow')",
    )
    .execute(sdk.pool())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO tool_operations (id, task_id, run_id, turn_id, session_id, round_id, execution_key, tool_use_id, tool, input_json, input_digest, origin, status)
         VALUES ('op-unsettled', 'task-recover', 'run-crashed', 'run-crashed', 'engine', 'r1', 'k1', 'k1', 'write_report', '{}', 'd1', 'checkpoint', 'intent')",
    )
    .execute(sdk.pool())
    .await
    .unwrap();

    let snap = sdk.idle_snapshot().await.unwrap();
    assert!(!snap.idle);
    assert_eq!(snap.active_runs, 1);
    assert_eq!(snap.pending_operations, 1);

    let wf = WorkflowHarness::new(WorkflowDefinition {
        id: "noop".into(),
        nodes: vec![],
    });
    let err = sdk
        .run(
            &task.id,
            "run-crashed",
            &[],
            &wf,
            &ScriptedTools {
                log: Arc::new(Mutex::new(Vec::new())),
            },
            None,
            4,
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("unresolved operation intents"));

    sqlx::query("UPDATE tool_operations SET status = 'reconciled_success', settled_at = datetime('now') WHERE id = 'op-unsettled'")
        .execute(sdk.pool())
        .await
        .unwrap();

    let receipt = sdk.prepare_drain(5, 30).unwrap();
    assert!(receipt.accepted);
    assert_eq!(receipt.epoch, 5);
    assert!(!sdk.prepare_drain(5, 30).unwrap().accepted);

    let drained_err = sdk
        .run(
            &task.id,
            "run-crashed",
            &[],
            &wf,
            &ScriptedTools {
                log: Arc::new(Mutex::new(Vec::new())),
            },
            None,
            4,
        )
        .await
        .unwrap_err();
    assert!(drained_err.to_string().contains("draining"));
}

/// Scenario 6: Enterprise policy/grant isolation and idempotent channel `Delivery` deduplication.
#[tokio::test]
async fn scenario_6_enterprise_grants_and_delivery_deduplication() {
    let dir = tempfile::tempdir().unwrap();
    let sdk = EngineSdk::open(dir.path()).await.unwrap();

    let grants = Grants::new(sdk.pool().clone());
    grants
        .add(&Grant {
            id: "grant-corp-1".into(),
            account: "enterprise-acct".into(),
            resource: "feishu".into(),
            action: "send".into(),
            destination: "chat-board".into(),
            content_hash: Some("hash-1".into()),
            scope: "session".into(),
            expires_at: None,
            revoked_version: 0,
            created_at: 1000,
        })
        .await
        .unwrap();

    let denied_personal = grants
        .consume(&GrantRequest {
            account: "personal-acct",
            resource: "feishu",
            action: "send",
            destination: "chat-board",
            content_hash: Some("hash-1"),
            now: 1001,
        })
        .await
        .unwrap();
    assert!(denied_personal.is_none());

    let allowed_corp = grants
        .consume(&GrantRequest {
            account: "enterprise-acct",
            resource: "feishu",
            action: "send",
            destination: "chat-board",
            content_hash: Some("hash-1"),
            now: 1001,
        })
        .await
        .unwrap();
    assert!(allowed_corp.is_some());

    let deliveries = Deliveries::new(sdk.pool().clone());
    let (_, first) = deliveries
        .enqueue(NewDelivery {
            id: "d-1",
            target_kind: "feishu",
            target_address: "chat-board",
            idempotency_key: "idem-corp-q3",
            task_id: None,
            run_id: None,
            payload_json: r#"{"summary":"ok"}"#,
        })
        .await
        .unwrap();
    let (_, duplicate) = deliveries
        .enqueue(NewDelivery {
            id: "d-2",
            target_kind: "feishu",
            target_address: "chat-board",
            idempotency_key: "idem-corp-q3",
            task_id: None,
            run_id: None,
            payload_json: r#"{"summary":"ok"}"#,
        })
        .await
        .unwrap();
    assert!(first);
    assert!(!duplicate);
}
