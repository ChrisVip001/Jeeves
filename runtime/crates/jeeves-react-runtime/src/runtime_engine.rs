//! Deterministic `RuntimeEngine` executing any Kernel `ExecutionStrategy` over `state.db`.
//! Owns admission, checkpoints, step/operation persistence, artifacts, and `DrainControl`.

use anyhow::{Result, ensure};
use jeeves_engine::domain::{
    AgentDefinition, AgentInstance, ArtifactRef, CheckpointEnvelope, EvidenceRecord, Observation,
    Operation, StepKind, StrategyKind, Task,
};
use jeeves_engine::lifecycle::{RunStatus, TaskExecutor};
use jeeves_engine::strategy::{
    DrainControl, DrainReceipt, ExecutionStrategy, IdleSnapshot, PrepareDrain, StrategyDecision,
    StrategyInput, VerifierContract,
};
use jeeves_state::{Artifacts, NewStep, NewTask, Runs, Steps, Tasks};
use sqlx::SqlitePool;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

/// Outcome returned when `RuntimeEngine::run_strategy` yields or settles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunOutcome {
    Completed {
        run_id: String,
        summary: String,
        steps_executed: i64,
        artifacts: Vec<ArtifactRef>,
    },
    AwaitingApproval {
        run_id: String,
        operation: Operation,
        checkpoint: CheckpointEnvelope,
        reason: String,
    },
    AwaitingExternal {
        run_id: String,
        checkpoint: CheckpointEnvelope,
        reason: String,
    },
    NeedsAttention {
        run_id: String,
        reason: String,
    },
    Failed {
        run_id: String,
        reason: String,
    },
}

/// Async external-effect dispatcher injected into `RuntimeEngine`.
pub trait ToolDispatcher: Send + Sync {
    fn dispatch<'a>(
        &'a self,
        op: &'a Operation,
    ) -> Pin<Box<dyn Future<Output = Result<Observation>> + Send + 'a>>;
}

/// Shared deterministic Runtime hosting pluggable `ExecutionStrategy` harnesses.
pub struct RuntimeEngine {
    pool: SqlitePool,
    drain_epoch: AtomicI32,
    draining: AtomicBool,
}

impl RuntimeEngine {
    pub fn new(pool: SqlitePool) -> Self {
        Self {
            pool,
            drain_epoch: AtomicI32::new(0),
            draining: AtomicBool::new(false),
        }
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Persist a reusable `AgentDefinition` and optional workspace/tenant `AgentInstance`.
    pub async fn register_agent(
        &self,
        def: &AgentDefinition,
        instance: Option<&AgentInstance>,
    ) -> Result<()> {
        let packs = serde_json::to_string(&def.capability_packs)?;
        sqlx::query(
            "INSERT INTO agent_definitions (id, name, strategy, capability_packs_json, policy_profile, system_prompt)
             VALUES (?, ?, ?, ?, ?, ?)
             ON CONFLICT(id) DO UPDATE SET
                 name = excluded.name,
                 strategy = excluded.strategy,
                 capability_packs_json = excluded.capability_packs_json,
                 policy_profile = excluded.policy_profile,
                 system_prompt = excluded.system_prompt",
        )
        .bind(&def.id)
        .bind(&def.name)
        .bind(def.strategy.as_str())
        .bind(&packs)
        .bind(&def.policy_profile)
        .bind(&def.system_prompt)
        .execute(&self.pool)
        .await?;

        if let Some(inst) = instance {
            let status = match inst.status {
                jeeves_engine::domain::AgentInstanceStatus::Active => "active",
                jeeves_engine::domain::AgentInstanceStatus::Paused => "paused",
                jeeves_engine::domain::AgentInstanceStatus::Retired => "retired",
            };
            sqlx::query(
                "INSERT INTO agent_instances (id, definition_id, tenant_id, workspace_root, status)
                 VALUES (?, ?, ?, ?, ?)
                 ON CONFLICT(id) DO UPDATE SET
                     definition_id = excluded.definition_id,
                     tenant_id = excluded.tenant_id,
                     workspace_root = excluded.workspace_root,
                     status = excluded.status",
            )
            .bind(&inst.id)
            .bind(&inst.definition_id)
            .bind(&inst.tenant_id)
            .bind(&inst.workspace_root)
            .bind(status)
            .execute(&self.pool)
            .await?;
        }
        Ok(())
    }

    /// Persist an independent `Task`. `conversation` is optional — tasks never require a chat session.
    pub async fn create_task(&self, task: &Task) -> Result<()> {
        let budget = serde_json::to_string(&task.budget)?;
        let session_id = task.conversation.as_ref().map(|c| c.session_id.as_str());
        Tasks::new(self.pool.clone())
            .create(NewTask {
                id: &task.id,
                session_id,
                title: &task.title,
                goal_condition: task.goal_condition.as_deref(),
                goal_draft: None,
                acceptance_json: "[]",
                budget_json: &budget,
                cwd: task.cwd.as_deref(),
                max_rounds: 8,
                tier: None,
            })
            .await?;
        if task.agent_definition_id.is_some() || task.agent_instance_id.is_some() {
            sqlx::query(
                "UPDATE agent_tasks SET agent_definition_id = ?, agent_instance_id = ? WHERE id = ?",
            )
            .bind(&task.agent_definition_id)
            .bind(&task.agent_instance_id)
            .bind(&task.id)
            .execute(&self.pool)
            .await?;
        }
        Ok(())
    }

    pub async fn idle_snapshot_async(&self) -> Result<IdleSnapshot> {
        Runs::new(self.pool.clone())
            .active_snapshot(self.drain_epoch.load(Ordering::Acquire))
            .await
    }

    /// Record explicit approval on a checkpoint waiting for an operation, enabling clean resume.
    pub async fn approve_checkpoint(&self, run_id: &str) -> Result<CheckpointEnvelope> {
        let mut envelope = self
            .load_checkpoint(run_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("missing checkpoint for run '{run_id}'"))?;
        crate::harness::grant_workflow_approval(&mut envelope)?;
        self.save_checkpoint(run_id, &envelope, "open").await?;
        Ok(envelope)
    }

    /// Drive a `Task` + `Run` with any `ExecutionStrategy` up to completion, wait, or `max_steps`.
    #[allow(clippy::too_many_arguments)]
    pub async fn run_strategy(
        &self,
        task_id: &str,
        run_id: &str,
        available_packs: &[String],
        strategy: &dyn ExecutionStrategy,
        dispatcher: &dyn ToolDispatcher,
        verifier: Option<&dyn VerifierContract>,
        max_steps: usize,
    ) -> Result<RunOutcome> {
        ensure!(
            !self.draining.load(Ordering::Acquire),
            "runtime is draining; refusing new execution admission"
        );
        let unresolved_intents: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM tool_operations WHERE run_id = ? AND status = 'intent'",
        )
        .bind(run_id)
        .fetch_one(&self.pool)
        .await?;
        ensure!(
            unresolved_intents == 0,
            "run '{run_id}' has unresolved operation intents; reconcile before resuming"
        );

        let task = Tasks::new(self.pool.clone())
            .get(task_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("task '{task_id}' not found"))?;
        let executor = match strategy.kind() {
            StrategyKind::Workflow => TaskExecutor::Workflow,
            StrategyKind::Hybrid => TaskExecutor::Hybrid,
            _ => TaskExecutor::React,
        };
        let runs = Runs::new(self.pool.clone());
        if runs.get(run_id).await?.is_none() {
            runs.start_with_strategy(
                run_id,
                task_id,
                task.session_id.as_deref(),
                Some(run_id),
                executor,
                strategy.kind(),
            )
            .await?;
        }
        sqlx::query("UPDATE agent_tasks SET status = 'running', current_turn_id = ?, updated_at = datetime('now') WHERE id = ?")
            .bind(run_id)
            .bind(task_id)
            .execute(&self.pool)
            .await?;

        let mut checkpoint = self.load_checkpoint(run_id).await?;
        let mut observations = Vec::new();
        let mut artifacts = Vec::new();
        let mut steps_executed = 0_i64;
        let session_key = task.session_id.as_deref().unwrap_or("engine");

        for _ in 0..max_steps {
            let step_seq = checkpoint.as_ref().map_or(1, |c| c.step_seq);
            let decision = strategy.plan_step(&StrategyInput {
                task_id: task_id.to_string(),
                run_id: run_id.to_string(),
                goal: task.title.clone(),
                step_seq,
                checkpoint: checkpoint.clone(),
                observations: observations.clone(),
                available_packs: available_packs.to_vec(),
            })?;

            match decision {
                StrategyDecision::Continue {
                    next_step,
                    operations,
                    checkpoint: next_cp,
                } => {
                    let step_kind_str = step_kind_label(next_step);
                    let steps = Steps::new(self.pool.clone());
                    for op in &operations {
                        let key = format!("{run_id}:{}:{}", op.step_seq, op.execution_key);
                        let step_id = steps
                            .begin(NewStep {
                                task_id,
                                run_id: Some(run_id),
                                seq: op.step_seq as i32,
                                kind: step_kind_str,
                                tool: Some(&op.tool),
                                input_json: Some(&op.input.to_string()),
                                idempotency_key: Some(&key),
                            })
                            .await?;
                        self.record_operation_intent(task_id, run_id, session_key, op)
                            .await?;

                        let obs = dispatcher.dispatch(op).await?;
                        self.settle_operation(op, &obs).await?;
                        steps
                            .close(
                                step_id,
                                if obs.success { "ok" } else { "failed" },
                                obs.output_digest.as_deref(),
                                Some(&obs.summary),
                            )
                            .await?;
                        for art in &obs.artifacts {
                            Artifacts::new(self.pool.clone())
                                .add(task_id, Some(&art.run_id), &art.path, art.bytes)
                                .await?;
                            artifacts.push(art.clone());
                        }
                        observations.push(obs);
                        steps_executed += 1;
                    }
                    self.save_checkpoint(run_id, &next_cp, "open").await?;
                    checkpoint = Some(next_cp);
                }
                StrategyDecision::AwaitApproval {
                    checkpoint: wait_cp,
                    operation,
                    reason,
                } => {
                    self.save_checkpoint(run_id, &wait_cp, "suspended").await?;
                    runs.close(run_id, RunStatus::Waiting, Some(&reason))
                        .await?;
                    sqlx::query("UPDATE agent_tasks SET status = 'suspended', suspend_reason = ?, updated_at = datetime('now') WHERE id = ?")
                        .bind(&reason)
                        .bind(task_id)
                        .execute(&self.pool)
                        .await?;
                    return Ok(RunOutcome::AwaitingApproval {
                        run_id: run_id.to_string(),
                        operation,
                        checkpoint: wait_cp,
                        reason,
                    });
                }
                StrategyDecision::AwaitExternal {
                    checkpoint: wait_cp,
                    reason,
                    ..
                } => {
                    self.save_checkpoint(run_id, &wait_cp, "suspended").await?;
                    runs.close(run_id, RunStatus::Waiting, Some(&reason))
                        .await?;
                    return Ok(RunOutcome::AwaitingExternal {
                        run_id: run_id.to_string(),
                        checkpoint: wait_cp,
                        reason,
                    });
                }
                StrategyDecision::VerifyAndFinish {
                    checkpoint: done_cp,
                    summary,
                } => {
                    if let Some(verifier) = verifier {
                        let ev: Vec<EvidenceRecord> = observations
                            .iter()
                            .filter_map(|o| {
                                o.output_digest.as_ref().map(|digest| EvidenceRecord {
                                    run_id: run_id.to_string(),
                                    task_id: task_id.to_string(),
                                    kind: "observation".into(),
                                    source_uri: o.operation_id.clone(),
                                    digest: digest.clone(),
                                    verified: o.success,
                                })
                            })
                            .collect();
                        let verdict = verifier.verify(&ev, &artifacts)?;
                        if !verdict.passed {
                            let reason =
                                format!("Verification failed: missing {:?}", verdict.missing);
                            self.save_checkpoint(run_id, &done_cp, "suspended").await?;
                            runs.close(run_id, RunStatus::Completed, Some(&reason))
                                .await?;
                            sqlx::query("UPDATE agent_tasks SET status = 'needs_attention', last_stop_reason = ?, updated_at = datetime('now') WHERE id = ?")
                                .bind(&reason)
                                .bind(task_id)
                                .execute(&self.pool)
                                .await?;
                            return Ok(RunOutcome::NeedsAttention {
                                run_id: run_id.to_string(),
                                reason,
                            });
                        }
                    }
                    self.save_checkpoint(run_id, &done_cp, "done").await?;
                    runs.close(run_id, RunStatus::Completed, Some(&summary))
                        .await?;
                    sqlx::query("UPDATE agent_tasks SET status = 'done', last_stop_reason = ?, finished_at = datetime('now'), updated_at = datetime('now') WHERE id = ?")
                        .bind(&summary)
                        .bind(task_id)
                        .execute(&self.pool)
                        .await?;
                    return Ok(RunOutcome::Completed {
                        run_id: run_id.to_string(),
                        summary,
                        steps_executed,
                        artifacts,
                    });
                }
                StrategyDecision::NeedsAttention { reason } => {
                    runs.close(run_id, RunStatus::Completed, Some(&reason))
                        .await?;
                    sqlx::query("UPDATE agent_tasks SET status = 'needs_attention', last_stop_reason = ?, updated_at = datetime('now') WHERE id = ?")
                        .bind(&reason)
                        .bind(task_id)
                        .execute(&self.pool)
                        .await?;
                    return Ok(RunOutcome::NeedsAttention {
                        run_id: run_id.to_string(),
                        reason,
                    });
                }
                StrategyDecision::Fail { reason } => {
                    runs.close(run_id, RunStatus::Failed, Some(&reason)).await?;
                    sqlx::query("UPDATE agent_tasks SET status = 'failed', last_stop_reason = ?, finished_at = datetime('now'), updated_at = datetime('now') WHERE id = ?")
                        .bind(&reason)
                        .bind(task_id)
                        .execute(&self.pool)
                        .await?;
                    return Ok(RunOutcome::Failed {
                        run_id: run_id.to_string(),
                        reason,
                    });
                }
            }
        }

        Ok(RunOutcome::NeedsAttention {
            run_id: run_id.to_string(),
            reason: format!("Exceeded max_steps ({max_steps})"),
        })
    }

    async fn load_checkpoint(&self, run_id: &str) -> Result<Option<CheckpointEnvelope>> {
        let raw: Option<String> = sqlx::query_scalar(
            "SELECT messages_json FROM turn_checkpoints WHERE turn_id = ? AND run_id = ?",
        )
        .bind(run_id)
        .bind(run_id)
        .fetch_optional(&self.pool)
        .await?;
        raw.map(|text| serde_json::from_str(&text).map_err(Into::into))
            .transpose()
    }

    async fn save_checkpoint(
        &self,
        run_id: &str,
        envelope: &CheckpointEnvelope,
        status: &str,
    ) -> Result<()> {
        let json = serde_json::to_string(envelope)?;
        sqlx::query(
            "INSERT INTO turn_checkpoints (turn_id, session_id, user_message, messages_json, iterations, status, run_id, step_seq, updated_at)
             VALUES (?, 'engine', '', ?, ?, ?, ?, ?, datetime('now'))
             ON CONFLICT(turn_id) DO UPDATE SET
                 messages_json = excluded.messages_json,
                 iterations = excluded.iterations,
                 status = excluded.status,
                 step_seq = excluded.step_seq,
                 updated_at = datetime('now')",
        )
        .bind(run_id)
        .bind(json)
        .bind(envelope.revision as i32)
        .bind(status)
        .bind(run_id)
        .bind(envelope.step_seq as i32)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn record_operation_intent(
        &self,
        task_id: &str,
        run_id: &str,
        session_id: &str,
        op: &Operation,
    ) -> Result<()> {
        sqlx::query(
            "INSERT INTO tool_operations
                (id, task_id, run_id, turn_id, session_id, round_id, execution_key, tool_use_id, tool, input_json, input_digest, origin, status)
             VALUES (?, ?, ?, ?, ?, 'r1', ?, ?, ?, ?, ?, 'checkpoint', 'intent')
             ON CONFLICT(id) DO NOTHING",
        )
        .bind(&op.id)
        .bind(task_id)
        .bind(run_id)
        .bind(run_id)
        .bind(session_id)
        .bind(&op.execution_key)
        .bind(&op.execution_key)
        .bind(&op.tool)
        .bind(op.input.to_string())
        .bind(&op.input_digest)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn settle_operation(&self, op: &Operation, obs: &Observation) -> Result<()> {
        let status = if obs.success { "succeeded" } else { "failed" };
        sqlx::query(
            "UPDATE tool_operations
             SET status = ?, output_digest = ?, output_preview = ?, evidence = ?, settled_at = datetime('now')
             WHERE id = ? AND status = 'intent'",
        )
        .bind(status)
        .bind(&obs.output_digest)
        .bind(&obs.summary)
        .bind(&obs.summary)
        .bind(&op.id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

impl DrainControl for RuntimeEngine {
    fn idle_snapshot(&self) -> IdleSnapshot {
        let epoch = self.drain_epoch.load(Ordering::Acquire);
        let draining = self.draining.load(Ordering::Acquire);
        IdleSnapshot {
            active_runs: i32::from(draining),
            pending_operations: 0,
            active_leases: 0,
            drain_epoch: epoch,
            idle: !draining,
        }
    }

    fn prepare_drain(&self, req: PrepareDrain) -> Result<DrainReceipt> {
        let current = self.drain_epoch.load(Ordering::Acquire);
        let accepted = req.epoch > current;
        if accepted {
            self.drain_epoch.store(req.epoch, Ordering::Release);
            self.draining.store(true, Ordering::Release);
        }
        Ok(DrainReceipt {
            epoch: self.drain_epoch.load(Ordering::Acquire),
            accepted,
            idle_snapshot: self.idle_snapshot(),
        })
    }
}

fn step_kind_label(kind: StepKind) -> &'static str {
    match kind {
        StepKind::Reasoning => "reasoning",
        StepKind::Planning => "plan",
        StepKind::WorkflowNode => "workflow_node",
        StepKind::ToolDispatch => "tool",
        StepKind::Verification => "verification",
        StepKind::Synthesis => "synthesis",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::{
        HybridHarness, ReActHarness, WorkflowDefinition, WorkflowHarness, WorkflowNode,
    };
    use jeeves_engine::lifecycle::TaskStatus;
    use jeeves_engine::strategy::VerificationVerdict;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    struct MockDispatcher {
        calls: Arc<Mutex<Vec<String>>>,
    }

    impl ToolDispatcher for MockDispatcher {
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
        let engine = RuntimeEngine::new(pool.clone());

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
        assert!(matches!(paused, RunOutcome::AwaitingApproval { .. }));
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
            RunOutcome::Completed { artifacts, .. } => {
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
                                status: jeeves_engine::domain::OperationStatus::Intent,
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
        assert!(matches!(h_done, RunOutcome::Completed { .. }));
        assert_eq!(
            h_calls.lock().unwrap().as_slice(),
            ["fetch_filing", "analyze_valuation", "emit_report"]
        );
    }
}
