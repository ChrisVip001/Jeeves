//! Concrete execution strategies. These only propose decisions over Core contracts.
use anyhow::Result;
use jeeves_kernel::{
    domain::{CheckpointEnvelope, Operation, StepKind, StrategyKind},
    strategy::{ModeIdentity, StepPolicy, StrategyDecision, StrategyInput},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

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

impl<F> ModeIdentity for Autonomous<F>
where
    F: Fn(&StrategyInput) -> Result<StrategyDecision> + Send + Sync,
{
    fn kind(&self) -> StrategyKind {
        StrategyKind::ReAct
    }
    fn revision(&self) -> String {
        self.revision.clone()
    }
}

impl<F> StepPolicy for Autonomous<F>
where
    F: Fn(&StrategyInput) -> Result<StrategyDecision> + Send + Sync,
{
    fn plan_step(&self, input: &StrategyInput) -> Result<StrategyDecision> {
        (self.decide)(input)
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

impl<F> jeeves_runtime::mode::ExecutionMode for Autonomous<F>
where
    F: Fn(&StrategyInput) -> Result<StrategyDecision> + Send + Sync,
{
    fn id(&self) -> &'static str {
        "autonomous"
    }
    fn advance<'a>(
        &'a self,
        run: &'a mut jeeves_runtime::mode::RunContext<'_>,
    ) -> jeeves_runtime::mode::Advancing<'a> {
        if run.has_turn() {
            Box::pin(run.harness())
        } else {
            Box::pin(run.drive(self))
        }
    }
}

pub struct Conversation;

impl ModeIdentity for Conversation {
    fn kind(&self) -> StrategyKind {
        StrategyKind::ReAct
    }
    fn revision(&self) -> String {
        "personal-turn-v1".into()
    }
}
impl jeeves_runtime::mode::ExecutionMode for Conversation {
    fn id(&self) -> &'static str {
        "autonomous"
    }
    fn advance<'a>(
        &'a self,
        run: &'a mut jeeves_runtime::mode::RunContext<'_>,
    ) -> jeeves_runtime::mode::Advancing<'a> {
        Box::pin(run.harness())
    }
}
