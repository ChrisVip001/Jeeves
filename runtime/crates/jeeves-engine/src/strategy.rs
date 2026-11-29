//! Execution Strategy Contract, CapabilityPack, Verifier, TriggerSource, and DrainControl.
//! Separates deterministic Runtime control from intelligent Harness decisions.

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::domain::{
    ArtifactRef, CheckpointEnvelope, EvidenceRecord, Observation, Operation, StepKind,
    StrategyKind, TriggerSpec,
};

/// Input passed by Runtime into a `Strategy` step evaluation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StrategyInput {
    pub task_id: String,
    pub run_id: String,
    pub goal: String,
    pub step_seq: i64,
    pub checkpoint: Option<CheckpointEnvelope>,
    pub observations: Vec<Observation>,
    pub available_packs: Vec<String>,
}

/// Deterministic decision returned by a `Strategy` back to Runtime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "camelCase")]
pub enum StrategyDecision {
    Continue {
        next_step: StepKind,
        operations: Vec<Operation>,
        checkpoint: CheckpointEnvelope,
    },
    AwaitApproval {
        checkpoint: CheckpointEnvelope,
        operation: Operation,
        reason: String,
    },
    AwaitExternal {
        checkpoint: CheckpointEnvelope,
        trigger: TriggerSpec,
        reason: String,
    },
    VerifyAndFinish {
        checkpoint: CheckpointEnvelope,
        summary: String,
    },
    NeedsAttention {
        reason: String,
    },
    Fail {
        reason: String,
    },
}

/// Pluggable execution strategy implemented by every Harness (`ReAct`, `Workflow`, `Hybrid`, ...).
pub trait ExecutionStrategy: Send + Sync {
    fn kind(&self) -> StrategyKind;
    fn plan_step(&self, input: &StrategyInput) -> Result<StrategyDecision>;
}

/// Declarative descriptor for a versioned domain `CapabilityPack`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityPackSpec {
    pub id: String,
    pub version: String,
    pub digest: String,
    pub allowed_tools: Vec<String>,
    pub default_strategy: StrategyKind,
}

/// Normalized inbound event produced by a `TriggerSource`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TriggerEvent {
    pub source: String,
    pub event_type: String,
    pub idempotency_key: String,
    pub payload: serde_json::Value,
}

/// Deterministic source contract implemented by schedulers and event connectors.
pub trait TriggerSource: Send + Sync {
    fn source_id(&self) -> &str;
    fn spec(&self) -> TriggerSpec;
}

/// Deterministic verification outcome computed from `EvidenceRecord`s and `ArtifactRef`s.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerificationVerdict {
    pub passed: bool,
    pub missing: Vec<String>,
    pub evidence_digests: Vec<String>,
}

/// Domain verifier contract executed before a Run can settle as verified.
pub trait VerifierContract: Send + Sync {
    fn verify(
        &self,
        evidence: &[EvidenceRecord],
        artifacts: &[ArtifactRef],
    ) -> Result<VerificationVerdict>;
}

/// Point-in-time liveness snapshot shared across local and hosted runtimes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IdleSnapshot {
    pub active_runs: i32,
    pub pending_operations: i32,
    pub active_leases: i32,
    pub drain_epoch: i32,
    pub idle: bool,
}

/// Explicit drain command parameterized by epoch for safe scale-down and restart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareDrain {
    pub epoch: i32,
    pub drain_timeout_secs: i32,
}

/// Outcome returned by `DrainControl` when preparing to quiesce an engine host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DrainReceipt {
    pub epoch: i32,
    pub accepted: bool,
    pub idle_snapshot: IdleSnapshot,
}

/// Uniform shutdown and scale-down contract implemented by engine hosts.
pub trait DrainControl: Send + Sync {
    fn idle_snapshot(&self) -> IdleSnapshot;
    fn prepare_drain(&self, req: PrepareDrain) -> Result<DrainReceipt>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{OperationStatus, Task};
    use crate::lifecycle::TaskStatus;
    use serde_json::json;

    struct EchoWorkflow;

    impl ExecutionStrategy for EchoWorkflow {
        fn kind(&self) -> StrategyKind {
            StrategyKind::Workflow
        }

        fn plan_step(&self, input: &StrategyInput) -> Result<StrategyDecision> {
            let op = Operation {
                id: "op-1".into(),
                run_id: input.run_id.clone(),
                step_seq: input.step_seq,
                execution_key: format!("wf:{}:{}", input.run_id, input.step_seq),
                tool: "emit_report".into(),
                input: json!({ "goal": input.goal }),
                input_digest: "digest-1".into(),
                status: OperationStatus::Intent,
            };
            Ok(StrategyDecision::Continue {
                next_step: StepKind::WorkflowNode,
                operations: vec![op],
                checkpoint: CheckpointEnvelope {
                    run_id: input.run_id.clone(),
                    step_seq: input.step_seq + 1,
                    strategy: StrategyKind::Workflow,
                    payload: json!({ "node": "step_1" }),
                    revision: 1,
                },
            })
        }
    }

    #[test]
    fn task_exists_independently_of_conversation_and_drives_non_react_strategy() {
        let task = Task {
            id: "task-api-1".into(),
            title: "Run nightly synthesis".into(),
            conversation: None,
            agent_definition_id: Some("def-researcher".into()),
            agent_instance_id: Some("inst-prod".into()),
            goal_condition: Some("report exists".into()),
            status: TaskStatus::Pending,
            cwd: Some("/tmp/work".into()),
            budget: Default::default(),
        };
        assert!(task.conversation.is_none());

        let strategy = EchoWorkflow;
        let decision = strategy
            .plan_step(&StrategyInput {
                task_id: task.id.clone(),
                run_id: "run-1".into(),
                goal: task.title.clone(),
                step_seq: 1,
                checkpoint: None,
                observations: vec![],
                available_packs: vec!["investment-research".into()],
            })
            .unwrap();
        match decision {
            StrategyDecision::Continue {
                next_step,
                operations,
                checkpoint,
            } => {
                assert_eq!(next_step, StepKind::WorkflowNode);
                assert_eq!(operations.len(), 1);
                assert_eq!(checkpoint.strategy, StrategyKind::Workflow);
            }
            other => panic!("unexpected decision: {other:?}"),
        }
    }
}
