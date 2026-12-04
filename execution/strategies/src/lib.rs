//! Concrete execution strategies. These only propose decisions over Core contracts.
use anyhow::{Result, ensure};
use jeeves_kernel::{
    domain::{CheckpointEnvelope, Observation, Operation, StepKind, StrategyKind},
    strategy::{ExecutionStrategy, StrategyDecision, StrategyInput},
    workflow::digest,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Node {
    pub id: String,
    pub tool: String,
    pub input: Value,
}

pub struct Autonomous<F> {
    revision: String,
    decide: F,
}

impl<F> Autonomous<F> {
    pub fn new(revision: impl Into<String>, decide: F) -> Self {
        Self {
            revision: revision.into(),
            decide,
        }
    }
}

impl<F> ExecutionStrategy for Autonomous<F>
where
    F: Fn(&StrategyInput) -> Result<StrategyDecision> + Send + Sync,
{
    fn kind(&self) -> StrategyKind {
        StrategyKind::ReAct
    }
    fn revision(&self) -> String {
        self.revision.clone()
    }
    fn plan_step(&self, input: &StrategyInput) -> Result<StrategyDecision> {
        (self.decide)(input)
    }
}

pub struct Workflow {
    nodes: Vec<Node>,
    revision: String,
}

impl Workflow {
    pub fn new(id: &str, nodes: Vec<Node>) -> Result<Self> {
        let revision = digest(&["workflow-v1", id, &serde_json::to_string(&nodes)?]);
        Ok(Self { nodes, revision })
    }
}

impl ExecutionStrategy for Workflow {
    fn kind(&self) -> StrategyKind {
        StrategyKind::Workflow
    }
    fn revision(&self) -> String {
        self.revision.clone()
    }
    fn plan_step(&self, input: &StrategyInput) -> Result<StrategyDecision> {
        if input.observations.iter().any(|o| !o.success) {
            return Ok(StrategyDecision::NeedsAttention {
                reason: "A workflow operation failed".into(),
            });
        }
        let index = usize::try_from(input.step_seq - 1)?;
        match self.nodes.get(index) {
            Some(node) => Ok(dispatch(input, self.kind(), node, Value::Null)),
            None => Ok(finish(input, self.kind(), "Workflow verified")),
        }
    }
}

/// The outer workflow owns branching and completion. A nested strategy proposes a
/// bounded investigation; it never receives the tool used by the final workflow node.
pub struct Hybrid<A, B> {
    before: Node,
    investigate: A,
    after: Node,
    branch: B,
    investigation_tools: BTreeSet<String>,
    revision: String,
}

impl<A: ExecutionStrategy, B> Hybrid<A, B> {
    pub fn new(
        id: &str,
        before: Node,
        investigate: A,
        after: Node,
        branch: B,
        investigation_tools: BTreeSet<String>,
    ) -> Result<Self> {
        ensure!(
            !investigation_tools.contains(&after.tool),
            "Investigation cannot invoke final workflow tool"
        );
        let revision = digest(&[
            "hybrid-v1",
            id,
            &serde_json::to_string(&before)?,
            &investigate.revision(),
            &serde_json::to_string(&after)?,
            &serde_json::to_string(&investigation_tools)?,
        ]);
        Ok(Self {
            before,
            investigate,
            after,
            branch,
            investigation_tools,
            revision,
        })
    }
}

impl<A, B> ExecutionStrategy for Hybrid<A, B>
where
    A: ExecutionStrategy,
    B: Fn(&Observation) -> Result<bool> + Send + Sync,
{
    fn kind(&self) -> StrategyKind {
        StrategyKind::Hybrid
    }
    fn revision(&self) -> String {
        self.revision.clone()
    }
    fn plan_step(&self, input: &StrategyInput) -> Result<StrategyDecision> {
        if input.observations.iter().any(|o| !o.success) {
            return Ok(StrategyDecision::NeedsAttention {
                reason: "A hybrid operation failed".into(),
            });
        }
        let Some(checkpoint) = &input.checkpoint else {
            return Ok(dispatch(
                input,
                self.kind(),
                &self.before,
                json!({"stage":"branch"}),
            ));
        };
        let after = || dispatch(input, self.kind(), &self.after, json!({"stage":"done"}));
        match checkpoint.payload.get("stage").and_then(Value::as_str) {
            Some("done") => return Ok(finish(input, self.kind(), "Hybrid workflow verified")),
            Some("branch") => {
                let observed = input
                    .observations
                    .first()
                    .ok_or_else(|| anyhow::anyhow!("Missing workflow observation"))?;
                if !(self.branch)(observed)? {
                    return Ok(after());
                }
            }
            Some("investigate") => {}
            _ => anyhow::bail!("Unknown Hybrid checkpoint stage"),
        }
        let mut nested = input.clone();
        nested.checkpoint = checkpoint
            .payload
            .get("inner")
            .map(|inner| CheckpointEnvelope {
                strategy: self.investigate.kind(),
                payload: inner.clone(),
                ..checkpoint.clone()
            });
        let wrapped = |mut cp: CheckpointEnvelope| {
            cp.payload = json!({"stage":"investigate","inner":cp.payload});
            cp.strategy = self.kind();
            cp.revision = revision(input);
            cp
        };
        Ok(match self.investigate.plan_step(&nested)? {
            StrategyDecision::Continue {
                next_step,
                operations,
                checkpoint,
            } => {
                ensure!(
                    operations
                        .iter()
                        .all(|op| self.investigation_tools.contains(&op.tool)),
                    "Investigation proposed a tool outside its scope"
                );
                StrategyDecision::Continue {
                    next_step,
                    operations,
                    checkpoint: wrapped(checkpoint),
                }
            }
            StrategyDecision::AwaitApproval { .. } => StrategyDecision::NeedsAttention {
                reason: "Investigation requested a privileged operation".into(),
            },
            StrategyDecision::AwaitExternal {
                checkpoint,
                trigger,
                reason,
            } => StrategyDecision::AwaitExternal {
                checkpoint: wrapped(checkpoint),
                trigger,
                reason,
            },
            StrategyDecision::VerifyAndFinish { .. } => after(),
            other => other,
        })
    }
}

fn revision(input: &StrategyInput) -> i64 {
    input.checkpoint.as_ref().map_or(1, |cp| cp.revision + 1)
}

pub fn dispatch(
    input: &StrategyInput,
    strategy: StrategyKind,
    node: &Node,
    payload: Value,
) -> StrategyDecision {
    StrategyDecision::Continue {
        next_step: StepKind::WorkflowNode,
        operations: vec![Operation::proposed(
            &input.run_id,
            input.step_seq,
            &node.id,
            &node.tool,
            node.input.clone(),
        )],
        checkpoint: CheckpointEnvelope {
            run_id: input.run_id.clone(),
            step_seq: input.step_seq + 1,
            strategy,
            payload,
            revision: revision(input),
        },
    }
}

pub fn finish(
    input: &StrategyInput,
    strategy: StrategyKind,
    summary: impl Into<String>,
) -> StrategyDecision {
    StrategyDecision::VerifyAndFinish {
        checkpoint: CheckpointEnvelope {
            run_id: input.run_id.clone(),
            step_seq: input.step_seq,
            strategy,
            payload: Value::Null,
            revision: revision(input),
        },
        summary: summary.into(),
    }
}
