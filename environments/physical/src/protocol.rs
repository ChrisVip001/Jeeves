//! Narrow, simulation-only interface between the local owner and the device
//! host. The session, local paths, credentials and model context stay local.
use serde::{Deserialize, Serialize};

/// Bound by the authenticated host. Never deserialize this from a client action.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub owner: String,
    pub goal_id: String,
    pub goal_revision: u64,
    pub operation: String,
    pub parcel: String,
    pub destination: String,
    pub input_ref: String,
    pub expires_unix: u64,
}

/// Only the simulation can inject fixture events such as arrival or lost mail.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Command {
    View,
    Observe,
    Submit,
    Stage,
    Arrive,
    LoseReceipt,
    Disconnect,
    Reconnect,
    Query,
    Cancel,
    Acknowledge,
    Stop,
    MoveParcel,
    ResetScene,
    Withdraw,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    ObserveAgain,
    Ready,
    Running,
    CancelRequested,
    Acknowledged,
    Stopped,
    Delivered,
    Failed,
    Unknown,
    Withdrawn,
}

/// A projection of independently assessed device facts. A submission count or
/// cancellation acknowledgement alone never proves delivery or a stop.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub status: Status,
    pub operation: String,
    pub observation: Option<String>,
    pub receipt: Option<String>,
    pub staged: Option<bool>,
    pub failure: Option<String>,
    pub submissions: u64,
    pub queries: u64,
    pub withdrawn: bool,
}
