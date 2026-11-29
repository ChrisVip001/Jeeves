//! Harness implementations behind the Kernel `ExecutionStrategy` contract.
//! Separates intelligent decision strategies (`ReActHarness`, `WorkflowHarness`, `HybridHarness`)
//! from deterministic `RuntimeEngine` lifecycle, checkpointing, and side-effect ledgers.

use anyhow::{Result, ensure};
use jeeves_engine::domain::{
    CheckpointEnvelope, Operation, OperationStatus, StepKind, StrategyKind,
};
use jeeves_engine::strategy::{ExecutionStrategy, StrategyDecision, StrategyInput};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Declarative node inside a deterministic `WorkflowDefinition`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowNode {
    pub id: String,
    pub kind: StepKind,
    pub tool: String,
    pub input: Value,
    #[serde(default)]
    pub requires_approval: bool,
}

/// Ordered workflow definition executed via `WorkflowHarness`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowDefinition {
    pub id: String,
    pub nodes: Vec<WorkflowNode>,
}

/// Deterministic workflow execution strategy sharing Runtime's lifecycle, approvals, and ledger.
pub struct WorkflowHarness {
    pub definition: WorkflowDefinition,
    pub strategy_kind: StrategyKind,
}

impl WorkflowHarness {
    pub fn new(definition: WorkflowDefinition) -> Self {
        Self {
            definition,
            strategy_kind: StrategyKind::Workflow,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkflowCheckpointState {
    next_index: usize,
    completed_nodes: Vec<String>,
    approved_step: Option<i64>,
}

fn operation_digest(tool: &str, input: &Value) -> String {
    jeeves_state::ledger::digest_of(format!("{tool}:{input}").as_bytes())
}

impl ExecutionStrategy for WorkflowHarness {
    fn kind(&self) -> StrategyKind {
        self.strategy_kind
    }

    fn plan_step(&self, input: &StrategyInput) -> Result<StrategyDecision> {
        let mut state: WorkflowCheckpointState = match &input.checkpoint {
            Some(cp) => serde_json::from_value(cp.payload.clone())?,
            None => WorkflowCheckpointState::default(),
        };

        if state.next_index >= self.definition.nodes.len() {
            return Ok(StrategyDecision::VerifyAndFinish {
                checkpoint: CheckpointEnvelope {
                    run_id: input.run_id.clone(),
                    step_seq: input.step_seq,
                    strategy: self.strategy_kind,
                    payload: serde_json::to_value(&state)?,
                    revision: input.checkpoint.as_ref().map_or(1, |c| c.revision + 1),
                },
                summary: format!(
                    "Workflow '{}' completed {} steps",
                    self.definition.id,
                    state.completed_nodes.len()
                ),
            });
        }

        let node = &self.definition.nodes[state.next_index];
        let exec_key = format!("wf:{}:{}:{}", self.definition.id, node.id, input.step_seq);
        let op = Operation {
            id: format!("op-{}-{}", input.run_id, input.step_seq),
            run_id: input.run_id.clone(),
            step_seq: input.step_seq,
            execution_key: exec_key,
            tool: node.tool.clone(),
            input: node.input.clone(),
            input_digest: operation_digest(&node.tool, &node.input),
            status: OperationStatus::Intent,
        };

        let revision = input.checkpoint.as_ref().map_or(1, |c| c.revision + 1);
        if node.requires_approval && state.approved_step != Some(input.step_seq) {
            return Ok(StrategyDecision::AwaitApproval {
                checkpoint: CheckpointEnvelope {
                    run_id: input.run_id.clone(),
                    step_seq: input.step_seq,
                    strategy: self.strategy_kind,
                    payload: serde_json::to_value(&state)?,
                    revision,
                },
                operation: op,
                reason: format!("Approval required before workflow node '{}'", node.id),
            });
        }

        state.completed_nodes.push(node.id.clone());
        state.next_index += 1;
        state.approved_step = None;

        Ok(StrategyDecision::Continue {
            next_step: node.kind,
            operations: vec![op],
            checkpoint: CheckpointEnvelope {
                run_id: input.run_id.clone(),
                step_seq: input.step_seq + 1,
                strategy: self.strategy_kind,
                payload: serde_json::to_value(&state)?,
                revision,
            },
        })
    }
}

/// Helper to mark an approval grant directly inside a workflow `CheckpointEnvelope`.
pub fn grant_workflow_approval(checkpoint: &mut CheckpointEnvelope) -> Result<()> {
    let mut state: WorkflowCheckpointState = serde_json::from_value(checkpoint.payload.clone())?;
    state.approved_step = Some(checkpoint.step_seq);
    checkpoint.payload = serde_json::to_value(state)?;
    checkpoint.revision += 1;
    Ok(())
}

/// Pluggable ReAct step decision harness over the shared `ExecutionStrategy` contract.
pub struct ReActHarness<F>
where
    F: Fn(&StrategyInput) -> Result<StrategyDecision> + Send + Sync,
{
    pub decide: F,
}

impl<F> ExecutionStrategy for ReActHarness<F>
where
    F: Fn(&StrategyInput) -> Result<StrategyDecision> + Send + Sync,
{
    fn kind(&self) -> StrategyKind {
        StrategyKind::ReAct
    }

    fn plan_step(&self, input: &StrategyInput) -> Result<StrategyDecision> {
        (self.decide)(input)
    }
}

/// Hybrid execution strategy combining deterministic workflow stages with an autonomous ReAct phase.
pub struct HybridHarness<F>
where
    F: Fn(&StrategyInput) -> Result<StrategyDecision> + Send + Sync,
{
    pub deterministic_prefix: WorkflowDefinition,
    pub autonomous_phase: ReActHarness<F>,
    pub deterministic_suffix: WorkflowDefinition,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum HybridStage {
    #[default]
    Prefix,
    Autonomous,
    Suffix,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HybridCheckpointState {
    stage: HybridStage,
    sub_state: Value,
}

impl<F> HybridHarness<F>
where
    F: Fn(&StrategyInput) -> Result<StrategyDecision> + Send + Sync,
{
    pub fn new(
        deterministic_prefix: WorkflowDefinition,
        autonomous_phase: ReActHarness<F>,
        deterministic_suffix: WorkflowDefinition,
    ) -> Self {
        Self {
            deterministic_prefix,
            autonomous_phase,
            deterministic_suffix,
        }
    }

    fn wrap_checkpoint(
        &self,
        stage: HybridStage,
        inner: CheckpointEnvelope,
        revision: i64,
    ) -> CheckpointEnvelope {
        CheckpointEnvelope {
            run_id: inner.run_id,
            step_seq: inner.step_seq,
            strategy: StrategyKind::Hybrid,
            payload: json!({
                "stage": stage,
                "subState": inner.payload,
            }),
            revision,
        }
    }
}

impl<F> ExecutionStrategy for HybridHarness<F>
where
    F: Fn(&StrategyInput) -> Result<StrategyDecision> + Send + Sync,
{
    fn kind(&self) -> StrategyKind {
        StrategyKind::Hybrid
    }

    fn plan_step(&self, input: &StrategyInput) -> Result<StrategyDecision> {
        let mut state: HybridCheckpointState = match &input.checkpoint {
            Some(cp) => serde_json::from_value(cp.payload.clone())?,
            None => HybridCheckpointState {
                stage: HybridStage::Prefix,
                sub_state: serde_json::to_value(WorkflowCheckpointState::default())?,
            },
        };
        let revision = input.checkpoint.as_ref().map_or(1, |c| c.revision + 1);

        let sub_input = |payload: Value| StrategyInput {
            task_id: input.task_id.clone(),
            run_id: input.run_id.clone(),
            goal: input.goal.clone(),
            step_seq: input.step_seq,
            checkpoint: input.checkpoint.as_ref().and_then(|c| {
                (!payload.is_null()).then(|| CheckpointEnvelope {
                    payload,
                    ..c.clone()
                })
            }),
            observations: input.observations.clone(),
            available_packs: input.available_packs.clone(),
        };

        if state.stage == HybridStage::Prefix {
            let wf = WorkflowHarness {
                definition: self.deterministic_prefix.clone(),
                strategy_kind: StrategyKind::Hybrid,
            };
            match wf.plan_step(&sub_input(state.sub_state.clone()))? {
                StrategyDecision::Continue {
                    next_step,
                    operations,
                    checkpoint,
                } => {
                    return Ok(StrategyDecision::Continue {
                        next_step,
                        operations,
                        checkpoint: self.wrap_checkpoint(HybridStage::Prefix, checkpoint, revision),
                    });
                }
                StrategyDecision::AwaitApproval {
                    checkpoint,
                    operation,
                    reason,
                } => {
                    return Ok(StrategyDecision::AwaitApproval {
                        checkpoint: self.wrap_checkpoint(HybridStage::Prefix, checkpoint, revision),
                        operation,
                        reason,
                    });
                }
                StrategyDecision::VerifyAndFinish { .. } => {
                    state.stage = HybridStage::Autonomous;
                    state.sub_state = Value::Null;
                }
                other => return Ok(other),
            }
        }

        if state.stage == HybridStage::Autonomous {
            match self
                .autonomous_phase
                .plan_step(&sub_input(state.sub_state.clone()))?
            {
                StrategyDecision::Continue {
                    next_step,
                    operations,
                    checkpoint,
                } => {
                    return Ok(StrategyDecision::Continue {
                        next_step,
                        operations,
                        checkpoint: self.wrap_checkpoint(
                            HybridStage::Autonomous,
                            checkpoint,
                            revision,
                        ),
                    });
                }
                StrategyDecision::AwaitApproval {
                    checkpoint,
                    operation,
                    reason,
                } => {
                    return Ok(StrategyDecision::AwaitApproval {
                        checkpoint: self.wrap_checkpoint(
                            HybridStage::Autonomous,
                            checkpoint,
                            revision,
                        ),
                        operation,
                        reason,
                    });
                }
                StrategyDecision::VerifyAndFinish { .. } => {
                    state.stage = HybridStage::Suffix;
                    state.sub_state = serde_json::to_value(WorkflowCheckpointState::default())?;
                }
                other => return Ok(other),
            }
        }

        ensure!(
            state.stage == HybridStage::Suffix,
            "unexpected hybrid execution stage"
        );
        let wf = WorkflowHarness {
            definition: self.deterministic_suffix.clone(),
            strategy_kind: StrategyKind::Hybrid,
        };
        match wf.plan_step(&sub_input(state.sub_state))? {
            StrategyDecision::Continue {
                next_step,
                operations,
                checkpoint,
            } => Ok(StrategyDecision::Continue {
                next_step,
                operations,
                checkpoint: self.wrap_checkpoint(HybridStage::Suffix, checkpoint, revision),
            }),
            StrategyDecision::AwaitApproval {
                checkpoint,
                operation,
                reason,
            } => Ok(StrategyDecision::AwaitApproval {
                checkpoint: self.wrap_checkpoint(HybridStage::Suffix, checkpoint, revision),
                operation,
                reason,
            }),
            StrategyDecision::VerifyAndFinish { checkpoint, .. } => {
                Ok(StrategyDecision::VerifyAndFinish {
                    checkpoint: self.wrap_checkpoint(HybridStage::Suffix, checkpoint, revision),
                    summary: "Hybrid workflow + autonomous synthesis verified".into(),
                })
            }
            other => Ok(other),
        }
    }
}
