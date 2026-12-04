//! Product-neutral entry for durable strategy runs. Hosts supply policy and tool I/O,
//! not operation replay, approval state or terminal settlement.
use anyhow::{Result, ensure};
use jeeves_kernel::{
    domain::{
        ArtifactRef, CheckpointEnvelope, EvidenceRecord, Observation, Operation, Task, TriggerSpec,
    },
    lifecycle::TaskStatus,
    strategy::{
        ApprovalRequest, CapabilityPackSpec, RunBinding, RunEvent, StepPolicy, StrategyDecision,
        StrategyInput, VerifierContract,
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
    Advanced {
        revision: i64,
    },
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
    fn inspect(&self, owner: &str, operation: &Operation) -> Result<Access>;

    /// An error means an unknown outcome, not an automatic retry. Return a failed
    /// observation only when the receiver has conclusively rejected the operation.
    fn agent(&self, op: &Operation) -> Result<crate::mode::AgentInput>;
    fn agent_observation(&self, op: &Operation, reply: String) -> Result<Observation>;

    fn dispatch<'a>(
        &'a self,
        operation: &'a Operation,
    ) -> Pin<Box<dyn Future<Output = Result<Observation>> + Send + 'a>>;
}

pub struct RuntimeEngine {
    pub(crate) pool: sqlx::SqlitePool,
    _ownership: Option<std::sync::Arc<DaemonLock>>,
    commands: Mutex<()>,
    approval_ttl_ms: i64,
}

impl RuntimeEngine {
    pub async fn open(home: &Path) -> Result<Self> {
        Self::with_approval_timeout(
            home,
            jeeves_config::Settings::default().approval_timeout_secs,
        )
        .await
    }

    pub async fn with_approval_timeout(home: &Path, seconds: i64) -> Result<Self> {
        ensure!(seconds > 0, "Approval timeout must be positive");
        std::fs::create_dir_all(home)?;
        let ownership = jeeves_state::lock::acquire(home).map_err(anyhow::Error::msg)?;
        let pool = jeeves_state::open(&home.join("state.db")).await?;
        Ok(Self::from_store(
            pool,
            Some(std::sync::Arc::new(ownership)),
            seconds,
        ))
    }

    /// Assemble a host over the scope it already owns. Embedded callers retain exclusive ownership.
    pub fn from_store(
        pool: sqlx::SqlitePool,
        owner: Option<std::sync::Arc<DaemonLock>>,
        approval_timeout_secs: i64,
    ) -> Self {
        Self {
            pool,
            _ownership: owner,
            commands: Mutex::new(()),
            approval_ttl_ms: approval_timeout_secs.max(1).saturating_mul(1000),
        }
    }

    pub async fn submit(&self, task: &Task, run: &str, binding: RunBinding) -> Result<()> {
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
        for value in [task.budget.wall_ms, task.budget.tokens, task.budget.tools]
            .into_iter()
            .flatten()
        {
            ensure!(value > 0, "Task budget must be positive");
        }
        ensure!(binding.max_steps > 0, "Execution budget must be positive");
        engine_store::admit(&self.pool, task, run, &binding).await
    }

    pub async fn validate_binding(
        &self,
        owner: &str,
        run: &str,
        current: &RunBinding,
    ) -> Result<()> {
        ensure!(
            self.owned(owner, run).await?.binding == *current,
            "Run binding changed since admission"
        );
        Ok(())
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
        if req.expires_at_ms <= chrono::Utc::now().timestamp_millis()
            || p.remaining.wall_ms.is_some_and(|left| left <= 0)
        {
            self.decline(&p, req.routes.expired.as_ref(), "Approval expired")
                .await?;
            anyhow::bail!("Approval expired")
        }
        if !allow && req.routes.denied.is_some() {
            self.decline(&p, req.routes.denied.as_ref(), "operation_rejected")
                .await?;
            return Ok(());
        }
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
            matches!(expected, TriggerSpec::Event { .. }),
            "A timed wait wakes at its bound instant"
        );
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
        engine_store::observed(&self.pool, &p, next, observation, Some(evidence), 0).await
    }

    pub async fn drive(
        &self,
        owner: &str,
        run: &str,
        mode: &dyn crate::mode::ExecutionMode,
        dispatcher: &dyn ToolDispatcher,
        verifier: &dyn VerifierContract,
        caps: &[CapabilityPackSpec],
    ) -> Result<RunOutcome> {
        loop {
            match self
                .advance_once(owner, run, mode, dispatcher, verifier, caps)
                .await?
            {
                RunOutcome::Advanced { .. } => continue,
                outcome => return Ok(outcome),
            }
        }
    }

    pub async fn advance_once(
        &self,
        owner: &str,
        run: &str,
        mode: &dyn crate::mode::ExecutionMode,
        dispatcher: &dyn ToolDispatcher,
        verifier: &dyn VerifierContract,
        caps: &[CapabilityPackSpec],
    ) -> Result<RunOutcome> {
        let mut run_context = crate::mode::RunContext::Task(crate::mode::TaskRun {
            engine: self,
            owner,
            run,
            dispatcher,
            verifier,
            caps,
        });
        match Self::advance(mode, &mut run_context).await? {
            crate::mode::Advance::Task(result) => Ok(*result),
            _ => {
                anyhow::bail!("Execution mode returned a turn for a durable run")
            }
        }
    }

    pub async fn advance(
        mode: &dyn crate::mode::ExecutionMode,
        ctx: &mut crate::mode::RunContext<'_>,
    ) -> Result<crate::mode::Advance> {
        mode.advance(ctx).await
    }

    pub(crate) async fn drive_steps(
        &self,
        owner: &str,
        run: &str,
        strategy: &dyn StepPolicy,
        dispatcher: &dyn ToolDispatcher,
        verifier: &dyn VerifierContract,
        caps: &[CapabilityPackSpec],
    ) -> Result<RunOutcome> {
        let mut registered = caps.to_vec();
        registered.sort_by(|a, b| a.id.cmp(&b.id));
        let _lock = self.commands.lock().await;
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
        if !matches!(&p.gate, Some(Gate::Intent { .. } | Gate::Attention(_)))
            && p.remaining.wall_ms.is_some_and(|left| left <= 0)
        {
            return self
                .attention(&p, "Execution deadline expired".into())
                .await;
        }
        if let Some(Gate::Approval(req) | Gate::Approved(req)) = &p.gate
            && req.expires_at_ms <= chrono::Utc::now().timestamp_millis()
        {
            return self
                .decline(&p, req.routes.expired.as_ref(), "Approval expired")
                .await;
        }
        let (approved, external) = match &p.gate {
            Some(Gate::Approval(request)) => {
                return Ok(RunOutcome::AwaitingApproval {
                    request: request.clone(),
                });
            }
            Some(Gate::External {
                trigger: TriggerSpec::OneShot { run_at },
                ..
            }) if chrono::DateTime::parse_from_rfc3339(run_at)? <= chrono::Utc::now() => {
                (None, Some(serde_json::json!({"runAt":run_at})))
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
        let mut input = StrategyInput {
            verification: None,
            run_id: run.into(),
            task_id: p.task.clone(),
            goal: p.title.clone(),
            step_seq: step,
            checkpoint: p.checkpoint.clone(),
            observations: observations.clone(),
            available_packs: p.binding.packs.iter().map(|pack| pack.id.clone()).collect(),
            approved_operation: approved.clone(),
            external_input: external,
        };
        let evidence = || -> Vec<EvidenceRecord> {
            observations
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
                .collect()
        };
        let decision = (|| {
            if strategy.needs_verdict(&input)? {
                input.verification = Some(verifier.verify(&evidence(), &artifacts)?);
            }
            strategy.plan_step(&input)
        })();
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
                    return Ok(RunOutcome::Advanced {
                        revision: checkpoint.revision,
                    });
                };
                if p.remaining.tools.is_some_and(|remaining| remaining <= 0) {
                    return self
                        .attention(&p, "Task tool budget exhausted".into())
                        .await;
                }
                use jeeves_security::Decision;
                let access = self
                    .authorize(&p, &op, step, dispatcher, false, approved.as_deref())
                    .await?;
                if let Decision::Deny(reason) = &access {
                    return self
                        .attention(&p, format!("Operation denied: {reason}"))
                        .await;
                }
                let fingerprint = op.fingerprint();
                if approved.as_ref().is_some_and(|grant| grant != &fingerprint) {
                    return self
                        .attention(&p, "Approved operation changed before dispatch".into())
                        .await;
                }
                if access == Decision::RequiresApproval && approved.is_none() {
                    return self
                        .ask(
                            &p,
                            p.checkpoint.as_ref(),
                            op,
                            "Live policy requires approval".into(),
                            Default::default(),
                        )
                        .await;
                }
                let agent = if next_step == jeeves_kernel::domain::StepKind::Reasoning {
                    ensure!(
                        p.binding.strategy != jeeves_kernel::domain::StrategyKind::Workflow,
                        "Workflow cannot call the model"
                    );
                    let mut step: jeeves_kernel::graph::AgentStep =
                        serde_json::from_value(op.input.clone())?;
                    if let Some(tokens) = p.remaining.tokens {
                        if tokens <= 0 {
                            return self
                                .attention(&p, "Task token budget exhausted".into())
                                .await;
                        }
                        if let Err(e) = jeeves_state::usage::Usage::new(self.pool.clone())
                            .check_task_budget_evidence(&p.task)
                            .await
                        {
                            return self.attention(&p, e.to_string()).await;
                        }
                        step.tokens = step.tokens.min(u32::try_from(tokens).unwrap_or(u32::MAX));
                    }
                    if let Some(ms) = p.remaining.wall_ms {
                        step.wall_ms = step.wall_ms.min(u32::try_from(ms).unwrap_or(u32::MAX));
                    }
                    if let Some(left) = p.remaining.tools {
                        step.tool_calls = step
                            .tool_calls
                            .min(u32::try_from(left - 1).unwrap_or(u32::MAX));
                    }
                    Some((step, dispatcher.agent(&op)?))
                } else {
                    None
                };
                let reserved = agent
                    .as_ref()
                    .filter(|(step, _)| !step.tools.is_empty())
                    .map_or(0, |(step, _)| step.tool_calls);
                let mut unused_tools = 0;
                engine_store::stage(&self.pool, &p, &op, &checkpoint, next_step, reserved).await?;
                let result = match agent {
                    Some((step, input)) => match self
                        .run_agent(owner, &op, &p.binding.allowed_tools, step, input)
                        .await
                    {
                        Ok((reply, used)) => {
                            unused_tools = reserved.saturating_sub(used);
                            dispatcher.agent_observation(&op, reply)
                        }
                        Err(e) => Ok(Observation {
                            operation_id: op.id.clone(),
                            success: false,
                            summary: e.to_string(),
                            output_digest: None,
                            artifacts: vec![],
                        }),
                    },
                    None => match p.remaining.wall_ms {
                        Some(ms) => match tokio::time::timeout(
                            std::time::Duration::from_millis(u64::try_from(ms)?),
                            dispatcher.dispatch(&op),
                        )
                        .await
                        {
                            Ok(result) => result,
                            Err(_) => return Ok(uncertain(op)),
                        },
                        None => dispatcher.dispatch(&op).await,
                    },
                };
                jeeves_state::usage::Usage::new(self.pool.clone())
                    .charge_pending(None, Some(run))
                    .await?;
                let observation = match result {
                    Ok(observation) if check_observation(&op, &observation).is_ok() => observation,
                    _ => return Ok(uncertain(op)),
                };
                engine_store::observed(
                    &self.pool,
                    &p,
                    &checkpoint,
                    &observation,
                    None,
                    unused_tools,
                )
                .await?;
                Ok(RunOutcome::Advanced {
                    revision: checkpoint.revision,
                })
            }
            StrategyDecision::AwaitApproval {
                routes,
                checkpoint,
                operation,
                reason,
            } => {
                self.check_checkpoint(&p, &checkpoint, step)?;
                if let jeeves_security::Decision::Deny(reason) = self
                    .authorize(&p, &operation, step, dispatcher, true, None)
                    .await?
                {
                    return self.attention(&p, reason).await;
                }
                ensure!(
                    approved.is_none(),
                    "Strategy did not consume the approval it requested"
                );
                return self
                    .ask(&p, Some(&checkpoint), operation, reason, routes)
                    .await;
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
                Ok(RunOutcome::AwaitingExternal {
                    revision: checkpoint.revision,
                    trigger,
                    reason,
                })
            }
            StrategyDecision::VerifyAndFinish {
                checkpoint,
                summary,
            } => {
                self.check_checkpoint(&p, &checkpoint, step)?;
                ensure!(approved.is_none(), "Cannot settle an unconsumed approval");
                let evidence = evidence();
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
                Ok(RunOutcome::Completed { summary, artifacts })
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
                Ok(RunOutcome::Failed { reason })
            }
        }
    }

    async fn owned(&self, owner: &str, run: &str) -> Result<Position> {
        let p = engine_store::load(&self.pool, run).await?;
        ensure!(p.binding.owner == owner, "Caller does not own this run");
        Ok(p)
    }

    async fn authorize(
        &self,
        p: &Position,
        op: &Operation,
        step: i64,
        dispatcher: &dyn ToolDispatcher,
        preview: bool,
        approval: Option<&str>,
    ) -> Result<jeeves_security::Decision> {
        use jeeves_security::{Action, Resource, Security, Subject};
        let access = if let Some(reason) = invalid_operation(p, op, step) {
            Err(reason)
        } else {
            dispatcher
                .inspect(&p.binding.owner, op)
                .map_err(|error| error.to_string())
        };
        let action = match &access {
            Err(reason) => Action::Unavailable(reason),
            Ok(_) if preview => Action::ApprovalRequired,
            Ok(_) if approval == Some(&op.fingerprint()) => Action::Reviewed,
            Ok(Access::ReadOnly) => Action::Read,
            Ok(Access::RequiresApproval) => Action::ApprovalRequired,
        };
        Security(&self.pool)
            .authorize(
                Subject {
                    id: &p.binding.owner,
                    run: Some(&p.run),
                    mode: None,
                },
                action,
                Resource {
                    tool: &op.tool,
                    digest: &op.input_digest,
                },
            )
            .await
    }

    async fn ask(
        &self,
        p: &Position,
        cp: Option<&CheckpointEnvelope>,
        operation: Operation,
        reason: String,
        routes: jeeves_kernel::strategy::ApprovalRoutes,
    ) -> Result<RunOutcome> {
        let revision = cp.map_or(1, |c| c.revision + 1);
        let req = ApprovalRequest {
            routes,
            expires_at_ms: chrono::Utc::now().timestamp_millis().saturating_add(
                self.approval_ttl_ms
                    .min(p.remaining.wall_ms.unwrap_or(i64::MAX)),
            ),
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

    async fn decline(
        &self,
        p: &Position,
        route: Option<&serde_json::Value>,
        reason: &str,
    ) -> Result<RunOutcome> {
        let Some(route) = route else {
            return self.attention(p, reason.into()).await;
        };
        let mut cp = p
            .checkpoint
            .clone()
            .ok_or_else(|| anyhow::anyhow!("Missing approval checkpoint"))?;
        cp.payload = route.clone();
        cp.step_seq += 1;
        cp.revision += 1;
        ensure!(
            cp.step_seq <= i64::from(p.binding.max_steps) + 1,
            "Approval route exceeds step budget"
        );
        engine_store::update(&self.pool, p, Some(&cp), None, reason).await?;
        Ok(RunOutcome::Advanced {
            revision: cp.revision,
        })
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
