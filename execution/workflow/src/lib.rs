//! Deterministic workflow execution, including explicit approval and external waits.
use anyhow::{Result, bail};
use jeeves_kernel::{
    domain::{Operation, StepKind, StrategyKind},
    graph::{BoundGraph, GraphActions, Node, checkpoint, finish, operation},
    strategy::{ModeIdentity, StepPolicy, StrategyDecision, StrategyInput},
};
use serde_json::Value;
use std::collections::BTreeMap;

pub struct Actions;

impl GraphActions for Actions {
    fn advance_node(
        &self,
        graph: &BoundGraph,
        input: &StrategyInput,
        mode: StrategyKind,
    ) -> Result<StrategyDecision> {
        let (id, node) = graph.current(input)?;
        let advance = |next: &str| StrategyDecision::Continue {
            operations: vec![],
            next_step: StepKind::WorkflowNode,
            checkpoint: checkpoint(input, mode, input.step_seq + 1, next),
        };
        if input.observations.last().is_some_and(|o| {
            !o.success
                && input
                    .checkpoint
                    .as_ref()
                    .and_then(|cp| cp.payload["handledFailure"].as_str())
                    != Some(o.operation_id.as_str())
        }) && !matches!(node, Node::Branch { .. } | Node::Fail { .. })
        {
            return Ok(StrategyDecision::NeedsAttention {
                reason: format!("A workflow operation failed before {id}"),
            });
        }
        Ok(match node {
            Node::Action {
                tool,
                input: key,
                next,
            }
            | Node::Approval {
                tool,
                input: key,
                next,
                ..
            } => {
                let args = graph.input(key)?;
                let proposed =
                    Operation::proposed(&input.run_id, input.step_seq, id, tool, args.clone());
                if let Some(approval) = &input.approved_operation {
                    anyhow::ensure!(
                        *approval == proposed.fingerprint(),
                        "Approved input or operation changed"
                    );
                }
                if matches!(node, Node::Approval { .. }) && input.approved_operation.is_none() {
                    let Node::Approval {
                        denied, expired, ..
                    } = node
                    else {
                        unreachable!()
                    };
                    StrategyDecision::AwaitApproval {
                        routes: jeeves_kernel::strategy::ApprovalRoutes {
                            denied: denied.as_ref().map(|id| serde_json::json!({"node":id})),
                            expired: expired.as_ref().map(|id| serde_json::json!({"node":id})),
                        },
                        checkpoint: checkpoint(input, mode, input.step_seq, id),
                        operation: proposed,
                        reason: format!("Approve workflow action {id}"),
                    }
                } else {
                    operation(input, mode, id, tool, args, next, StepKind::WorkflowNode)
                }
            }
            Node::Wait { trigger, next } => {
                if input.external_input.is_some() {
                    advance(next)
                } else {
                    StrategyDecision::AwaitExternal {
                        checkpoint: checkpoint(input, mode, input.step_seq, id),
                        trigger: trigger.clone(),
                        reason: format!("Waiting at {id}"),
                    }
                }
            }
            Node::Branch {
                source,
                pointer,
                equals,
                yes,
                no,
            } => {
                let next = if graph.branch(input, *source, pointer, equals)? {
                    yes
                } else {
                    no
                };
                let mut checkpoint = checkpoint(input, mode, input.step_seq + 1, next);
                if let Some(failed) = input.observations.last().filter(|obs| !obs.success) {
                    checkpoint.payload["handledFailure"] =
                        Value::String(failed.operation_id.clone());
                }
                StrategyDecision::Continue {
                    operations: vec![],
                    next_step: StepKind::WorkflowNode,
                    checkpoint,
                }
            }
            Node::Fail { reason } => StrategyDecision::Fail {
                reason: reason.clone(),
            },
            Node::Finish { summary } => finish(input, mode, summary),
            Node::Agent { .. } => bail!("Agent steps require Hybrid execution"),
        })
    }
}

pub struct Workflow(BoundGraph);

impl Workflow {
    pub fn load(data: &str, identity: &str, bindings: BTreeMap<String, Value>) -> Result<Self> {
        Ok(Self(BoundGraph::load(
            data,
            StrategyKind::Workflow,
            identity,
            bindings,
        )?))
    }
}
impl ModeIdentity for Workflow {
    fn revision(&self) -> String {
        self.0.revision()
    }
    fn kind(&self) -> StrategyKind {
        StrategyKind::Workflow
    }
}
impl StepPolicy for Workflow {
    fn needs_verdict(&self, input: &StrategyInput) -> Result<bool> {
        self.0.needs_verdict(input)
    }
    fn plan_step(&self, input: &StrategyInput) -> Result<StrategyDecision> {
        Actions.advance_node(&self.0, input, self.kind())
    }
}

impl jeeves_runtime::mode::ExecutionMode for Workflow {
    fn id(&self) -> &'static str {
        "workflow"
    }
    fn advance<'a>(
        &'a self,
        run: &'a mut jeeves_runtime::mode::RunContext<'_>,
    ) -> jeeves_runtime::mode::Advancing<'a> {
        Box::pin(run.drive(self))
    }
}
