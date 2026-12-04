//! Immutable workflow graph and checkpoint cursor shared by execution modes.
use crate::{
    domain::{CheckpointEnvelope, Operation, StepKind, StrategyKind, TriggerSpec},
    strategy::{StrategyDecision, StrategyInput},
    workflow::digest,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Graph {
    pub start: String,
    pub nodes: BTreeMap<String, Node>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Node {
    Action {
        tool: String,
        input: Option<String>,
        next: String,
    },
    Approval {
        denied: Option<String>,
        expired: Option<String>,
        tool: String,
        input: Option<String>,
        next: String,
    },
    Wait {
        trigger: TriggerSpec,
        next: String,
    },
    Branch {
        #[serde(default)]
        source: BranchSource,
        pointer: String,
        equals: Value,
        yes: String,
        no: String,
    },
    Agent {
        tool: String,
        turn: AgentStep,
        next: String,
    },
    Fail {
        reason: String,
    },
    Finish {
        summary: String,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BranchSource {
    #[default]
    Output,
    Result,
    Verification,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentStep {
    pub goal: String,
    pub tools: BTreeSet<String>,
    pub tokens: u32,
    pub wall_ms: u32,
    pub calls: u32,
    #[serde(default)]
    pub tool_calls: u32,
    pub acceptance: String,
}

impl Graph {
    pub fn validate(&self, mode: StrategyKind, bindings: &BTreeMap<String, Value>) -> Result<()> {
        ensure!(
            self.nodes.contains_key(&self.start),
            "Unknown workflow start node"
        );
        let mut queue = vec![&self.start];
        let mut reached = BTreeSet::new();
        let mut terminal = false;
        while let Some(id) = queue.pop() {
            if !reached.insert(id) {
                continue;
            }
            let node = self
                .nodes
                .get(id)
                .with_context(|| format!("Unknown workflow node {id}"))?;
            ensure!(!id.trim().is_empty(), "Empty workflow node ID");
            if let Node::Approval {
                denied, expired, ..
            } = node
            {
                queue.extend(denied.iter().chain(expired));
            }
            match node {
                Node::Action { tool, input, next }
                | Node::Approval {
                    tool, input, next, ..
                } => {
                    ensure!(!tool.trim().is_empty(), "Missing action tool at {id}");
                    if let Some(key) = input {
                        ensure!(bindings.contains_key(key), "Missing input {key} at {id}");
                    }
                    queue.push(next);
                }
                Node::Agent { tool, turn, next } => {
                    ensure!(
                        mode == StrategyKind::Hybrid,
                        "Workflow cannot contain an agent node"
                    );
                    ensure!(
                        !tool.is_empty()
                            && !turn.goal.trim().is_empty()
                            && turn.acceptance == "nonempty_text"
                            && turn.wall_ms > 0
                            && turn.tokens > 0
                            && turn.calls > 0
                            && (turn.tools.is_empty() || turn.tool_calls > 0),
                        "Invalid agent contract at {id}"
                    );
                    queue.push(next);
                }
                Node::Branch {
                    pointer, yes, no, ..
                } => {
                    ensure!(
                        pointer.is_empty() || pointer.starts_with('/'),
                        "Invalid JSON pointer at {id}"
                    );
                    queue.extend([yes, no]);
                }
                Node::Wait { next, trigger } => {
                    match trigger {
                        TriggerSpec::Event { source, event_type } => ensure!(
                            !source.trim().is_empty() && !event_type.trim().is_empty(),
                            "Invalid workflow event at {id}"
                        ),
                        TriggerSpec::OneShot { run_at } => {
                            chrono::DateTime::parse_from_rfc3339(run_at)?;
                        }
                        _ => anyhow::bail!(
                            "Workflow waits require an event or one-shot time at {id}"
                        ),
                    }
                    queue.push(next);
                }
                Node::Fail { .. } | Node::Finish { .. } => terminal = true,
            }
        }
        ensure!(
            terminal && reached.len() == self.nodes.len(),
            "Workflow must reach a finish and all declared nodes"
        );
        Ok(())
    }
}

pub struct BoundGraph {
    graph: Graph,
    bindings: BTreeMap<String, Value>,
    revision: String,
}

impl BoundGraph {
    pub fn load(
        data: &str,
        mode: StrategyKind,
        identity: &str,
        bindings: BTreeMap<String, Value>,
    ) -> Result<Self> {
        let graph: Graph = serde_json::from_str(data)?;
        graph.validate(mode, &bindings)?;
        let revision = digest(&[
            identity,
            mode.as_str(),
            data,
            &serde_json::to_string(&bindings)?,
        ]);
        Ok(Self {
            graph,
            bindings,
            revision,
        })
    }

    pub fn revision(&self) -> String {
        self.revision.clone()
    }

    pub fn current<'a>(&'a self, input: &StrategyInput) -> Result<(&'a str, &'a Node)> {
        let id = match &input.checkpoint {
            Some(cp) => cp.payload["node"]
                .as_str()
                .context("Invalid workflow cursor")?,
            None => &self.graph.start,
        };
        self.graph
            .nodes
            .get_key_value(id)
            .map(|(k, v)| (k.as_str(), v))
            .context("Unknown workflow cursor")
    }

    pub fn agent_contract(&self, id: &str) -> Result<&AgentStep> {
        match self.graph.nodes.get(id) {
            Some(Node::Agent { turn, .. }) => Ok(turn),
            _ => anyhow::bail!("Expected an agent node at {id}"),
        }
    }

    pub fn input(&self, key: &Option<String>) -> Result<Value> {
        match key {
            Some(key) => self
                .bindings
                .get(key)
                .cloned()
                .context("Missing bound action input"),
            None => Ok(Value::Null),
        }
    }

    pub fn needs_verdict(&self, input: &StrategyInput) -> Result<bool> {
        Ok(matches!(
            self.current(input)?.1,
            Node::Branch {
                source: BranchSource::Verification,
                ..
            }
        ))
    }

    pub fn branch(
        &self,
        input: &StrategyInput,
        source: BranchSource,
        pointer: &str,
        equals: &Value,
    ) -> Result<bool> {
        let value: Value = match source {
            BranchSource::Verification => serde_json::to_value(
                input
                    .verification
                    .as_ref()
                    .context("Missing verifier conclusion")?,
            )?,
            BranchSource::Result => serde_json::to_value(
                input
                    .observations
                    .last()
                    .context("Branch needs an observation")?,
            )?,
            BranchSource::Output => serde_json::from_str(
                &input
                    .observations
                    .last()
                    .context("Branch needs an observation")?
                    .summary,
            )?,
        };
        Ok(value.pointer(pointer).context("Branch field missing")? == equals)
    }
}

pub fn checkpoint(
    input: &StrategyInput,
    mode: StrategyKind,
    step: i64,
    node: &str,
) -> CheckpointEnvelope {
    CheckpointEnvelope {
        run_id: input.run_id.clone(),
        step_seq: step,
        strategy: mode,
        payload: json!({"node":node}),
        revision: input.checkpoint.as_ref().map_or(1, |cp| cp.revision + 1),
    }
}

pub trait GraphActions: Send + Sync {
    fn advance_node(
        &self,
        graph: &BoundGraph,
        input: &StrategyInput,
        mode: StrategyKind,
    ) -> Result<StrategyDecision>;
}

pub fn operation(
    input: &StrategyInput,
    mode: StrategyKind,
    id: &str,
    tool: &str,
    args: Value,
    next: &str,
    kind: StepKind,
) -> StrategyDecision {
    StrategyDecision::Continue {
        next_step: kind,
        operations: vec![Operation::proposed(
            &input.run_id,
            input.step_seq,
            id,
            tool,
            args,
        )],
        checkpoint: checkpoint(input, mode, input.step_seq + 1, next),
    }
}

pub fn finish(
    input: &StrategyInput,
    mode: StrategyKind,
    summary: impl Into<String>,
) -> StrategyDecision {
    StrategyDecision::VerifyAndFinish {
        checkpoint: checkpoint(input, mode, input.step_seq, ""),
        summary: summary.into(),
    }
}
