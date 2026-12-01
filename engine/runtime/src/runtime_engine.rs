//! Deterministic `RuntimeEngine` executing any Kernel `ExecutionStrategy` over `state.db`.
//! Owns admission, checkpoints, step/operation persistence, artifacts, and `DrainControl`.

use anyhow::{Result, ensure};
use jeeves_kernel::domain::{
    AgentDefinition, AgentInstance, ArtifactRef, CheckpointEnvelope, EvidenceRecord, Observation,
    Operation, StepKind, StrategyKind, Task,
};
use jeeves_kernel::lifecycle::{RunStatus, TaskExecutor};
use jeeves_kernel::strategy::{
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
        jeeves_state::engine_store::upsert_definition(
            &self.pool,
            &def.id,
            &def.name,
            def.strategy.as_str(),
            &packs,
            &def.policy_profile,
            &def.system_prompt,
        )
        .await?;

        if let Some(inst) = instance {
            let status = match inst.status {
                jeeves_kernel::domain::AgentInstanceStatus::Active => "active",
                jeeves_kernel::domain::AgentInstanceStatus::Paused => "paused",
                jeeves_kernel::domain::AgentInstanceStatus::Retired => "retired",
            };
            jeeves_state::engine_store::upsert_instance(
                &self.pool,
                &inst.id,
                &inst.definition_id,
                &inst.tenant_id,
                inst.workspace_root.as_deref(),
                status,
            )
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
            jeeves_state::engine_store::link_task_agent(
                &self.pool,
                &task.id,
                task.agent_definition_id.as_deref(),
                task.agent_instance_id.as_deref(),
            )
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
        if let Some(obj) = envelope.payload.as_object_mut() {
            obj.insert("approvedStep".into(), serde_json::json!(envelope.step_seq));
        }
        envelope.revision += 1;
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
        let unresolved_intents =
            jeeves_state::engine_store::unresolved_intents(&self.pool, run_id).await?;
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
        jeeves_state::engine_store::task_running(&self.pool, task_id, run_id).await?;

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
                    jeeves_state::engine_store::task_suspended(&self.pool, task_id, &reason)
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
                            jeeves_state::engine_store::task_needs_attention(
                                &self.pool, task_id, &reason,
                            )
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
                    jeeves_state::engine_store::task_done(&self.pool, task_id, &summary).await?;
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
                    jeeves_state::engine_store::task_needs_attention(&self.pool, task_id, &reason)
                        .await?;
                    return Ok(RunOutcome::NeedsAttention {
                        run_id: run_id.to_string(),
                        reason,
                    });
                }
                StrategyDecision::Fail { reason } => {
                    runs.close(run_id, RunStatus::Failed, Some(&reason)).await?;
                    jeeves_state::engine_store::task_failed(&self.pool, task_id, &reason).await?;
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
        let raw = jeeves_state::engine_store::load_envelope(&self.pool, run_id).await?;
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
        jeeves_state::engine_store::save_envelope(
            &self.pool,
            run_id,
            &json,
            envelope.revision as i32,
            status,
            envelope.step_seq as i32,
        )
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
        jeeves_state::engine_store::record_intent(
            &self.pool,
            &jeeves_state::engine_store::OperationIntent {
                id: &op.id,
                task_id,
                run_id,
                session_id,
                execution_key: &op.execution_key,
                tool: &op.tool,
                input_json: &op.input.to_string(),
                input_digest: &op.input_digest,
            },
        )
        .await?;
        Ok(())
    }

    async fn settle_operation(&self, op: &Operation, obs: &Observation) -> Result<()> {
        jeeves_state::engine_store::settle_intent(
            &self.pool,
            &op.id,
            obs.success,
            obs.output_digest.as_deref(),
            &obs.summary,
        )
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
