//! Clean-slate Architecture 2.0 domain entities and value types.
//! Zero-IO contracts shared across Kernel, Runtime, Harness, Capabilities, and Applications.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::lifecycle::{RunStatus, TaskStatus};

/// Named intelligence execution strategy bound to a `Run`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StrategyKind {
    DirectResponse,
    #[serde(rename = "react")]
    ReAct,
    PlanAndExecute,
    AdaptivePlanning,
    Workflow,
    Hybrid,
    MultiAgent,
    EventDriven,
}

impl StrategyKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DirectResponse => "direct_response",
            Self::ReAct => "react",
            Self::PlanAndExecute => "plan_and_execute",
            Self::AdaptivePlanning => "adaptive_planning",
            Self::Workflow => "workflow",
            Self::Hybrid => "hybrid",
            Self::MultiAgent => "multi_agent",
            Self::EventDriven => "event_driven",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "direct_response" | "directResponse" => Some(Self::DirectResponse),
            "react" => Some(Self::ReAct),
            "plan_and_execute" | "planAndExecute" => Some(Self::PlanAndExecute),
            "adaptive_planning" | "adaptivePlanning" => Some(Self::AdaptivePlanning),
            "workflow" => Some(Self::Workflow),
            "hybrid" => Some(Self::Hybrid),
            "multi_agent" | "multiAgent" => Some(Self::MultiAgent),
            "event_driven" | "eventDriven" => Some(Self::EventDriven),
            _ => None,
        }
    }
}

impl std::fmt::Display for StrategyKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Reusable capability, strategy, and policy specification for an Agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentDefinition {
    pub id: String,
    pub name: String,
    pub strategy: StrategyKind,
    pub capability_packs: Vec<String>,
    pub policy_profile: String,
    pub system_prompt: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentInstanceStatus {
    Active,
    Paused,
    Retired,
}

/// Scoped runtime binding of an `AgentDefinition` inside a tenant or workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentInstance {
    pub id: String,
    pub definition_id: String,
    pub tenant_id: String,
    pub workspace_root: Option<String>,
    pub status: AgentInstanceStatus,
}

/// Optional reference to an interaction thread; never the owning container of a `Task`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationRef {
    pub session_id: String,
    pub source: String,
    pub turn_id: Option<String>,
}

/// Hard resource envelope enforced deterministically by Runtime.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Budget {
    pub wall_ms: Option<i64>,
    pub tokens: Option<i64>,
    pub tools: Option<i64>,
}

/// A top-level objective created via conversation, API, schedule, event, or delegation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: String,
    pub title: String,
    pub conversation: Option<ConversationRef>,
    pub agent_definition_id: Option<String>,
    pub agent_instance_id: Option<String>,
    pub goal_condition: Option<String>,
    pub status: TaskStatus,
    pub cwd: Option<String>,
    pub budget: Budget,
}

/// One concrete execution attempt of a `Task` under a fixed `StrategyKind`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    pub id: String,
    pub task_id: String,
    pub strategy: StrategyKind,
    pub status: RunStatus,
    pub rounds: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepKind {
    Reasoning,
    Planning,
    WorkflowNode,
    ToolDispatch,
    Verification,
    Synthesis,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    Running,
    Succeeded,
    Failed,
    Waiting,
}

/// Trackable execution unit inside a `Run` (reasoning, workflow node, verification, etc.).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    pub run_id: String,
    pub seq: i64,
    pub kind: StepKind,
    pub status: StepStatus,
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationStatus {
    Intent,
    Succeeded,
    Failed,
    ReconciledSuccess,
    ReconciledFailure,
    NotExecuted,
}

/// Side-effecting or external-environment interaction proposed inside a `Step`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Operation {
    pub id: String,
    pub run_id: String,
    pub step_seq: i64,
    pub execution_key: String,
    pub tool: String,
    pub input: Value,
    pub input_digest: String,
    pub status: OperationStatus,
}

/// Structured result and environmental feedback produced by an `Operation` or `Step`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Observation {
    pub operation_id: String,
    pub success: bool,
    pub output_digest: Option<String>,
    pub summary: String,
    pub artifacts: Vec<ArtifactRef>,
}

/// Deterministic recoverable execution state persisted by Runtime across restarts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointEnvelope {
    pub run_id: String,
    pub step_seq: i64,
    pub strategy: StrategyKind,
    pub payload: Value,
    pub revision: i64,
}

/// Deliverable produced during a `Run`, uniquely scoped by `(run_id, path)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactRef {
    pub run_id: String,
    pub path: String,
    pub bytes: i64,
    pub sha256: Option<String>,
}

/// Structured evidence supporting a verification verdict or conclusion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceRecord {
    pub run_id: String,
    pub task_id: String,
    pub kind: String,
    pub source_uri: String,
    pub digest: String,
    pub verified: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryState {
    Pending,
    Sending,
    Delivered,
    Failed,
}

/// First-class idempotent outbound/channel delivery record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryRecord {
    pub id: String,
    pub target_kind: String,
    pub target_address: String,
    pub idempotency_key: String,
    pub task_id: Option<String>,
    pub run_id: Option<String>,
    pub payload: Value,
    pub state: DeliveryState,
    pub remote_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalScope {
    Once,
    Session,
    Day,
    Always,
}

/// Scoped, revocable permission grant bound to policy revision and expiry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalGrant {
    pub id: String,
    pub account: String,
    pub resource: String,
    pub action: String,
    pub destination: String,
    pub content_hash: Option<String>,
    pub scope: ApprovalScope,
    pub expires_at: Option<i64>,
    pub revoked_version: i64,
}

/// Trigger source definition unifying cron, interval, event-driven, and one-shot duties.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TriggerSpec {
    Cron {
        expression: String,
        zone: Option<String>,
    },
    Interval {
        interval_seconds: u64,
        anchor: Option<String>,
    },
    Event {
        source: String,
        event_type: String,
    },
    OneShot {
        run_at: String,
    },
}

/// Persistent recurring or event-driven duty producing scheduled occurrences and tasks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResponsibilityDef {
    pub id: String,
    pub purpose: String,
    pub trigger: TriggerSpec,
    pub revision: i64,
    pub budget: Budget,
    pub expires_ms: i64,
}

impl Serialize for TaskStatus {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for TaskStatus {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw)
            .ok_or_else(|| serde::de::Error::custom(format!("unknown task status: {raw}")))
    }
}

impl Serialize for RunStatus {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for RunStatus {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        match raw.as_str() {
            "running" => Ok(Self::Running),
            "waiting" => Ok(Self::Waiting),
            "completed" => Ok(Self::Completed),
            "failed" => Ok(Self::Failed),
            "cancelled" => Ok(Self::Cancelled),
            _ => Err(serde::de::Error::custom(format!(
                "unknown run status: {raw}"
            ))),
        }
    }
}
