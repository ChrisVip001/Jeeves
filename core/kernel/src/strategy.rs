//! Execution Strategy Contract, CapabilityPack, Verifier, and DrainControl.
//! Separates deterministic Runtime control from intelligent Harness decisions.

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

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
    pub verification: Option<VerificationVerdict>,
    pub available_packs: Vec<String>,
    pub approved_operation: Option<String>,
    pub external_input: Option<serde_json::Value>,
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
        routes: ApprovalRoutes,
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
pub trait ModeIdentity: Send + Sync {
    fn kind(&self) -> StrategyKind;
    fn revision(&self) -> String;
}

pub trait StepPolicy: ModeIdentity {
    fn needs_verdict(&self, _input: &StrategyInput) -> Result<bool> {
        Ok(false)
    }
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
    fn revision(&self) -> &str;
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

    impl ModeIdentity for EchoWorkflow {
        fn revision(&self) -> String {
            "echo-v1".into()
        }
        fn kind(&self) -> StrategyKind {
            StrategyKind::Workflow
        }
    }
    impl StepPolicy for EchoWorkflow {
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
                verification: None,
                observations: vec![],
                available_packs: vec!["custom-pack".into()],
                approved_operation: None,
                external_input: None,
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

/// Immutable execution selection. The host authenticates the owner and restricts the tool
/// set before admission. Live dispatch policy can still deny an operation on any attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunBinding {
    pub owner: String,
    pub profile_id: String,
    pub profile_version: String,
    pub strategy: StrategyKind,
    pub strategy_revision: String,
    pub packs: Vec<CapabilityPackSpec>,
    pub allowed_tools: BTreeSet<String>,
    pub verifier_revision: String,
    pub max_steps: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalRoutes {
    pub denied: Option<serde_json::Value>,
    pub expired: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalRequest {
    pub routes: ApprovalRoutes,
    pub expires_at_ms: i64,
    pub revision: i64,
    pub operation: Operation,
    pub fingerprint: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunEvent {
    pub cursor: i64,
    pub sequence: i64,
    pub kind: String,
    pub detail: Option<String>,
}

impl Operation {
    /// Stable identity for one operation at one run/step. The Core checks it before dispatch.
    pub fn proposed(run: &str, step: i64, key: &str, tool: &str, input: serde_json::Value) -> Self {
        let seq = step.to_string();
        Self {
            id: crate::workflow::digest(&[run, &seq, key]),
            run_id: run.into(),
            step_seq: step,
            execution_key: key.into(),
            tool: tool.into(),
            input_digest: crate::workflow::digest(&[tool, &input.to_string()]),
            input,
            status: crate::domain::OperationStatus::Intent,
        }
    }

    pub fn fingerprint(&self) -> String {
        crate::workflow::digest(&[&self.id, &self.input_digest])
    }
}
