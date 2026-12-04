//! Product-neutral entry for durable strategy runs. Hosts supply policy and tool I/O,
//! not operation replay, approval state or terminal settlement.
use anyhow::{Result, ensure};
use jeeves_kernel::{
    domain::{
        ArtifactRef, CheckpointEnvelope, EvidenceRecord, Observation, Operation, Task, TriggerSpec,
    },
    lifecycle::TaskStatus,
    strategy::{
        ApprovalRequest, CapabilityPackSpec, ExecutionStrategy, RunBinding, RunEvent,
        StrategyDecision, StrategyInput, VerifierContract,
    },
};
use jeeves_state::{
    Events,
    engine_store::{self, Gate, Position},
    lock::DaemonLock,
};
use serde::Serialize;
use std::{future::Future, path::Path, pin::Pin};
use tokio::sync::Mutex;

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum RunOutcome {
    Completed {
        summary: String,
        artifacts: Vec<ArtifactRef>,
    },
    AwaitingApproval {
        request: ApprovalRequest,
    },
    AwaitingExternal {
        revision: i64,
        trigger: TriggerSpec,
        reason: String,
    },
    UncertainOperation {
        operation: Operation,
        reason: String,
    },
    Paused {
        reason: String,
    },
    NeedsAttention {
        reason: String,
    },
    Failed {
        reason: String,
    },
    Cancelled,
}

/// Authorization is evaluated against live host policy immediately before staging intent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    ReadOnly,
    RequiresApproval,
}

pub trait ToolDispatcher: Send + Sync {
    fn authorize(&self, owner: &str, operation: &Operation) -> Result<Access>;

    /// An error means an unknown outcome, not an automatic retry. Return a failed
    /// observation only when the receiver has conclusively rejected the operation.
    fn dispatch<'a>(
        &'a self,
        operation: &'a Operation,
    ) -> Pin<Box<dyn Future<Output = Result<Observation>> + Send + 'a>>;
}

pub struct RuntimeEngine {
    pool: sqlx::SqlitePool,
    _ownership: DaemonLock,
    commands: Mutex<()>,
}

impl RuntimeEngine {
    pub async fn open(home: &Path) -> Result<Self> {
        std::fs::create_dir_all(home)?;
        let ownership = jeeves_state::lock::acquire(home).map_err(anyhow::Error::msg)?;
        let pool = jeeves_state::open(&home.join("state.db")).await?;
        Ok(Self {
            pool,
            _ownership: ownership,
            commands: Mutex::new(()),
        })
    }

    pub async fn submit(&self, task: &Task, run: &str, mut binding: RunBinding) -> Result<()> {
        let _lock = self.commands.lock().await;
        ensure!(
            task.status == TaskStatus::Pending
                && !task.id.trim().is_empty()
                && !task.title.trim().is_empty(),
            "Invalid pending task"
        );
        ensure!(
            [
                run,
                &binding.owner,
                &binding.profile_id,
                &binding.profile_version,
                &binding.strategy_revision,
                &binding.verifier_revision
            ]
            .iter()
            .all(|s| !s.trim().is_empty()),
            "A run must bind owner, profile, strategy and verifier revisions"
        );
        ensure!(
            task.budget.wall_ms.is_none() && task.budget.tokens.is_none(),
            "The strategy entry supports a durable step/tool cap. Model adapters enforce their own metering"
        );
        if let Some(cap) = task.budget.tools {
            binding.max_steps = binding.max_steps.min(u32::try_from(cap)?);
        }
        ensure!(binding.max_steps > 0, "Execution budget must be positive");
        engine_store::admit(&self.pool, task, run, &binding).await
    }

    pub async fn task_status(&self, owner: &str, run: &str) -> Result<TaskStatus> {
        Ok(self.owned(owner, run).await?.task_status)
    }

    pub async fn events(&self, owner: &str, run: &str, after: i64) -> Result<(Vec<RunEvent>, i64)> {
        let p = self.owned(owner, run).await?;
        let (rows, cursor) = Events::new(self.pool.clone())
            .since(after, Some(&p.task), 100)
            .await?;
        Ok((
            rows.into_iter()
                .map(|row| RunEvent {
                    cursor: row.id,
                    sequence: i64::from(row.seq),
                    kind: row.kind,
                    detail: row.detail,
                })
                .collect(),
            cursor,
        ))
    }

    pub async fn decide(
        &self,
        owner: &str,
        run: &str,
        revision: i64,
        fingerprint: &str,
        allow: bool,
    ) -> Result<()> {
        let _lock = self.commands.lock().await;
        let p = self.owned(owner, run).await?;
        let Some(Gate::Approval(req)) = &p.gate else {
            anyhow::bail!("There is no pending approval")
        };
        ensure!(
            req.revision == revision && req.fingerprint == fingerprint,
            "Approval no longer matches the pending operation"
        );
        let gate = if allow {
            Gate::Approved(req.clone())
        } else {
            Gate::Attention("Operation rejected by the owner".into())
        };
        engine_store::update(
            &self.pool,
            &p,
            p.checkpoint.as_ref(),
            Some(&gate),
            if allow {
                "operation_approved"
            } else {
                "operation_rejected"
            },
        )
        .await
    }

    pub async fn signal(
        &self,
        owner: &str,
        run: &str,
        trigger: &TriggerSpec,
        revision: i64,
        payload: serde_json::Value,
    ) -> Result<()> {
        let _lock = self.commands.lock().await;
        let p = self.owned(owner, run).await?;
        let Some(Gate::External {
            trigger: expected, ..
        }) = &p.gate
        else {
            anyhow::bail!("Run is not awaiting a signal")
        };
        ensure!(
            trigger == expected
                && p.checkpoint
                    .as_ref()
                    .is_some_and(|cp| cp.revision == revision),
            "Event does not match the admitted trigger revision"
        );
        engine_store::update(
            &self.pool,
            &p,
            p.checkpoint.as_ref(),
            Some(&Gate::Signaled(payload)),
            "strategy_signaled",
        )
        .await
    }

    pub async fn pause(&self, owner: &str, run: &str) -> Result<()> {
        let _lock = self.commands.lock().await;
        let p = self.owned(owner, run).await?;
        ensure!(
            p.gate.is_none() && p.task_status.is_open(),
            "Run is not at a pausable boundary"
        );
        engine_store::update(
            &self.pool,
            &p,
            p.checkpoint.as_ref(),
            Some(&Gate::Paused("Paused by owner".into())),
            "strategy_paused",
        )
        .await
    }

    pub async fn resume(&self, owner: &str, run: &str) -> Result<()> {
        let _lock = self.commands.lock().await;
        let p = self.owned(owner, run).await?;
        ensure!(
            matches!(p.gate, Some(Gate::Paused(_))),
            "Run is not paused by owner"
        );
        engine_store::update(
            &self.pool,
            &p,
            p.checkpoint.as_ref(),
            None,
            "strategy_resumed",
        )
        .await
    }

    /// Stop an execution at a durable boundary without discarding an unknown operation.
    pub async fn cancel(&self, owner: &str, run: &str) -> Result<()> {
        let _lock = self.commands.lock().await;
        let p = self.owned(owner, run).await?;
        if p.task_status == TaskStatus::Cancelled {
            return Ok(());
        }
        ensure!(p.task_status.is_open(), "Run has already settled");
        ensure!(
            !matches!(p.gate, Some(Gate::Intent { .. })),
            "Reconcile the unresolved operation before cancellation"
        );
        engine_store::finish(
            &self.pool,
            &p,
            p.checkpoint.as_ref(),
            TaskStatus::Cancelled,
            "Cancelled by owner",
            None,
        )
        .await
    }

    pub async fn reconcile(
        &self,
        owner: &str,
        run: &str,
        fingerprint: &str,
        observation: &Observation,
        evidence: &str,
    ) -> Result<()> {
        let _lock = self.commands.lock().await;
        let p = self.owned(owner, run).await?;
        let Some(Gate::Intent { operation, next }) = &p.gate else {
            anyhow::bail!("No operation needs reconciliation")
        };
        ensure!(
            operation.fingerprint() == fingerprint && !evidence.trim().is_empty(),
            "Reconciliation needs exact operation and receiver evidence"
        );
        check_observation(operation, observation)?;
        engine_store::observed(&self.pool, &p, next, observation, Some(evidence)).await
    }

    pub async fn drive(
        &self,
        owner: &str,
        run: &str,
        strategy: &dyn ExecutionStrategy,
        dispatcher: &dyn ToolDispatcher,
        verifier: &dyn VerifierContract,
        caps: &[CapabilityPackSpec],
    ) -> Result<RunOutcome> {
        let mut registered = caps.to_vec();
        registered.sort_by(|a, b| a.id.cmp(&b.id));
        let _lock = self.commands.lock().await;
        loop {
            let p = self.owned(owner, run).await?;
            ensure!(
                p.binding.strategy == strategy.kind()
                    && p.binding.strategy_revision == strategy.revision()
                    && p.binding.verifier_revision == verifier.revision()
                    && p.binding.packs == registered,
                "Registered strategy, capabilities or verifier no longer match this run"
            );
            let observations = engine_store::observations(&self.pool, run).await?;
            let artifacts: Vec<_> = observations
                .iter()
                .flat_map(|o| o.artifacts.clone())
                .collect();
            let stop = p.reason.clone().unwrap_or_default();
            match p.task_status {
                TaskStatus::Done => {
                    return Ok(RunOutcome::Completed {
                        summary: stop,
                        artifacts,
                    });
                }
                TaskStatus::Failed => return Ok(RunOutcome::Failed { reason: stop }),
                TaskStatus::Cancelled => return Ok(RunOutcome::Cancelled),
                _ => {}
            }
            let (approved, external) = match &p.gate {
                Some(Gate::Approval(request)) => {
                    return Ok(RunOutcome::AwaitingApproval {
                        request: request.clone(),
                    });
                }
                Some(Gate::External { trigger, reason }) => {
                    return Ok(RunOutcome::AwaitingExternal {
                        revision: p.checkpoint.as_ref().map_or(0, |cp| cp.revision),
                        trigger: trigger.clone(),
                        reason: reason.clone(),
                    });
                }
                Some(Gate::Intent { operation, .. }) => return Ok(uncertain(operation.clone())),
                Some(Gate::Paused(reason)) => {
                    return Ok(RunOutcome::Paused {
                        reason: reason.clone(),
                    });
                }
                Some(Gate::Attention(reason)) => {
                    return Ok(RunOutcome::NeedsAttention {
                        reason: reason.clone(),
                    });
                }
                Some(Gate::Approved(req)) => (Some(req.fingerprint.clone()), None),
                Some(Gate::Signaled(input)) => (None, Some(input.clone())),
                None => (None, None),
            };
            let step = p.checkpoint.as_ref().map_or(1, |cp| cp.step_seq);
            let decision = strategy.plan_step(&StrategyInput {
                run_id: run.into(),
                task_id: p.task.clone(),
                goal: p.title.clone(),
                step_seq: step,
                checkpoint: p.checkpoint.clone(),
                observations: observations.clone(),
                available_packs: p.binding.packs.iter().map(|pack| pack.id.clone()).collect(),
                approved_operation: approved.clone(),
                external_input: external,
            });
            let decision = match decision {
                Ok(decision) => decision,
                Err(error) => {
                    return self
                        .attention(&p, format!("Strategy could not make a decision: {error}"))
                        .await;
                }
            };
            match decision {
                StrategyDecision::Continue {
                    mut operations,
                    checkpoint,
                    next_step,
                } => {
                    self.check_checkpoint(&p, &checkpoint, step + 1)?;
                    if step > i64::from(p.binding.max_steps) {
                        return self
                            .attention(&p, "Execution step budget exhausted".into())
                            .await;
                    }
                    ensure!(
                        operations.len() <= 1,
                        "A durable strategy can dispatch one operation per checkpoint"
                    );
                    let Some(op) = operations.pop() else {
                        ensure!(
                            approved.is_none(),
                            "Cannot advance past an unconsumed approval"
                        );
                        engine_store::update(
                            &self.pool,
                            &p,
                            Some(&checkpoint),
                            None,
                            "strategy_advanced",
                        )
                        .await?;
                        continue;
                    };
                    if let Some(reason) = invalid_operation(&p, &op, step) {
                        return self.attention(&p, reason).await;
                    }
                    let access = match dispatcher.authorize(owner, &op) {
                        Ok(access) => access,
                        Err(error) => {
                            return self
                                .attention(&p, format!("Operation denied: {error}"))
                                .await;
                        }
                    };
                    let fingerprint = op.fingerprint();
                    if approved.as_ref().is_some_and(|grant| grant != &fingerprint) {
                        return self
                            .attention(&p, "Approved operation changed before dispatch".into())
                            .await;
                    }
                    if access == Access::RequiresApproval && approved.is_none() {
                        return self
                            .ask(
                                &p,
                                p.checkpoint.as_ref(),
                                op,
                                "Live policy requires approval".into(),
                            )
                            .await;
                    }
                    engine_store::stage(&self.pool, &p, &op, &checkpoint, next_step).await?;
                    let observation = match dispatcher.dispatch(&op).await {
                        Ok(observation) if check_observation(&op, &observation).is_ok() => {
                            observation
                        }
                        _ => return Ok(uncertain(op)),
                    };
                    engine_store::observed(&self.pool, &p, &checkpoint, &observation, None).await?;
                }
                StrategyDecision::AwaitApproval {
                    checkpoint,
                    operation,
                    reason,
                } => {
                    self.check_checkpoint(&p, &checkpoint, step)?;
                    if let Some(reason) = invalid_operation(&p, &operation, step) {
                        return self.attention(&p, reason).await;
                    }
                    ensure!(
                        approved.is_none(),
                        "Strategy did not consume the approval it requested"
                    );
                    return self.ask(&p, Some(&checkpoint), operation, reason).await;
                }
                StrategyDecision::AwaitExternal {
                    checkpoint,
                    trigger,
                    reason,
                } => {
                    self.check_checkpoint(&p, &checkpoint, step)?;
                    ensure!(
                        approved.is_none(),
                        "Cannot wait on an external event after approval"
                    );
                    let gate = Gate::External {
                        trigger: trigger.clone(),
                        reason: reason.clone(),
                    };
                    engine_store::update(
                        &self.pool,
                        &p,
                        Some(&checkpoint),
                        Some(&gate),
                        "strategy_waiting",
                    )
                    .await?;
                    return Ok(RunOutcome::AwaitingExternal {
                        revision: checkpoint.revision,
                        trigger,
                        reason,
                    });
                }
                StrategyDecision::VerifyAndFinish {
                    checkpoint,
                    summary,
                } => {
                    self.check_checkpoint(&p, &checkpoint, step)?;
                    ensure!(approved.is_none(), "Cannot settle an unconsumed approval");
                    let evidence: Vec<_> = observations
                        .iter()
                        .filter_map(|obs| {
                            Some(EvidenceRecord {
                                run_id: run.into(),
                                task_id: p.task.clone(),
                                kind: "observation".into(),
                                source_uri: obs.operation_id.clone(),
                                digest: obs.output_digest.clone()?,
                                verified: obs.success,
                            })
                        })
                        .collect();
                    let verdict = match verifier.verify(&evidence, &artifacts) {
                        Ok(verdict) => verdict,
                        Err(error) => {
                            return self
                                .attention(&p, format!("Verification unavailable: {error}"))
                                .await;
                        }
                    };
                    if !verdict.passed {
                        return self
                            .attention(
                                &p,
                                format!("Verification failed: {}", verdict.missing.join(", ")),
                            )
                            .await;
                    }
                    engine_store::finish(
                        &self.pool,
                        &p,
                        Some(&checkpoint),
                        TaskStatus::Done,
                        &summary,
                        Some(&serde_json::to_string(&verdict)?),
                    )
                    .await?;
                    return Ok(RunOutcome::Completed { summary, artifacts });
                }
                StrategyDecision::NeedsAttention { reason } => {
                    return self.attention(&p, reason).await;
                }
                StrategyDecision::Fail { reason } => {
                    engine_store::finish(
                        &self.pool,
                        &p,
                        p.checkpoint.as_ref(),
                        TaskStatus::Failed,
                        &reason,
                        None,
                    )
                    .await?;
                    return Ok(RunOutcome::Failed { reason });
                }
            }
        }
    }

    async fn owned(&self, owner: &str, run: &str) -> Result<Position> {
        let p = engine_store::load(&self.pool, run).await?;
        ensure!(p.binding.owner == owner, "Caller does not own this run");
        Ok(p)
    }

    async fn ask(
        &self,
        p: &Position,
        cp: Option<&CheckpointEnvelope>,
        operation: Operation,
        reason: String,
    ) -> Result<RunOutcome> {
        let revision = cp.map_or(1, |c| c.revision + 1);
        let req = ApprovalRequest {
            revision,
            fingerprint: operation.fingerprint(),
            operation,
            reason,
        };
        engine_store::update(
            &self.pool,
            p,
            cp,
            Some(&Gate::Approval(req.clone())),
            "operation_approval_requested",
        )
        .await?;
        Ok(RunOutcome::AwaitingApproval { request: req })
    }

    async fn attention(&self, p: &Position, reason: String) -> Result<RunOutcome> {
        engine_store::update(
            &self.pool,
            p,
            p.checkpoint.as_ref(),
            Some(&Gate::Attention(reason.clone())),
            "strategy_needs_attention",
        )
        .await?;
        Ok(RunOutcome::NeedsAttention { reason })
    }

    fn check_checkpoint(&self, p: &Position, cp: &CheckpointEnvelope, step: i64) -> Result<()> {
        ensure!(
            cp.run_id == p.run
                && cp.strategy == p.binding.strategy
                && cp.step_seq == step
                && cp.revision == p.checkpoint.as_ref().map_or(1, |old| old.revision + 1),
            "Invalid checkpoint lineage"
        );
        Ok(())
    }
}

fn invalid_operation(p: &Position, op: &Operation, step: i64) -> Option<String> {
    if *op != Operation::proposed(&p.run, step, &op.execution_key, &op.tool, op.input.clone()) {
        return Some("Operation does not match its run, step and input identity".into());
    }
    (!p.binding.allowed_tools.contains(&op.tool))
        .then(|| format!("Tool '{}' is outside the admitted scope", op.tool))
}

fn check_observation(op: &Operation, obs: &Observation) -> Result<()> {
    ensure!(
        op.id == obs.operation_id
            && obs
                .artifacts
                .iter()
                .all(|a| a.run_id == op.run_id && a.bytes >= 0),
        "Observation or artifact does not belong to the operation"
    );
    Ok(())
}

fn uncertain(operation: Operation) -> RunOutcome {
    RunOutcome::UncertainOperation {
        operation,
        reason: "Operation outcome unknown; receiver evidence is required before resuming".into(),
    }
}
