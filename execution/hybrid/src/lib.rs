//! Hybrid combines deterministic graph actions with explicitly scoped Harness steps.
use anyhow::Result;
use jeeves_kernel::{
    domain::{StepKind, StrategyKind},
    graph::{BoundGraph, GraphActions, Node, operation},
    strategy::{ModeIdentity, StepPolicy, StrategyDecision, StrategyInput},
};
use serde_json::Value;
use std::collections::BTreeMap;

pub struct Hybrid {
    graph: BoundGraph,
    actions: Box<dyn GraphActions>,
}

impl Hybrid {
    pub fn load(
        data: &str,
        identity: &str,
        bindings: BTreeMap<String, Value>,
        actions: Box<dyn GraphActions>,
    ) -> Result<Self> {
        Ok(Self {
            graph: BoundGraph::load(data, StrategyKind::Hybrid, identity, bindings)?,
            actions,
        })
    }
}

impl ModeIdentity for Hybrid {
    fn revision(&self) -> String {
        self.graph.revision()
    }
    fn kind(&self) -> StrategyKind {
        StrategyKind::Hybrid
    }
}
impl StepPolicy for Hybrid {
    fn needs_verdict(&self, input: &StrategyInput) -> Result<bool> {
        self.graph.needs_verdict(input)
    }
    fn plan_step(&self, input: &StrategyInput) -> Result<StrategyDecision> {
        let (id, node) = self.graph.current(input)?;
        if let Node::Agent { tool, turn, next } = node {
            if input.observations.last().is_some_and(|o| !o.success) {
                return Ok(StrategyDecision::NeedsAttention {
                    reason: format!("Agent node {id} lacks a successful predecessor"),
                });
            }
            return Ok(operation(
                input,
                self.kind(),
                id,
                tool,
                serde_json::to_value(turn)?,
                next,
                StepKind::Reasoning,
            ));
        }
        self.actions.advance_node(&self.graph, input, self.kind())
    }
}

impl jeeves_runtime::mode::ExecutionMode for Hybrid {
    fn id(&self) -> &'static str {
        "hybrid"
    }
    fn advance<'a>(
        &'a self,
        run: &'a mut jeeves_runtime::mode::RunContext<'_>,
    ) -> jeeves_runtime::mode::Advancing<'a> {
        Box::pin(run.drive(self))
    }
}
