#![cfg_attr(not(test), deny(unused_crate_dependencies))]
//! Robot handoff goals and outcomes. Only the receiver can confirm an effect.
use jeeves_kernel::{Environment, Error, Model};
use jeeves_runtime::Goal;
use jeeves_runtime::Outcome;
use serde::Serialize;
use std::io;

/// Scope agreed with the delegator. The host supplies the authorized environment.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Handoff {
    pub source: String,
    pub device: String,
    pub requester: String,
    pub goal: String,
    pub revision: u64,
    pub operation: String,
    pub parcel: String,
    pub destination: String,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct Evidence {
    #[serde(flatten)]
    pub handoff: Handoff,
    pub at: u64,
}

/// Host projection of the device report, independent of the model's reply.
pub enum Observation {
    Scene {
        ready: bool,
        recipient_unverified: bool,
    },
    Running,
    CancelRequested {
        acknowledged_at: Option<u64>,
    },
    Cancelled {
        stopped_at: Option<u64>,
        staged: Option<bool>,
    },
    Succeeded {
        last_seen: Option<u64>,
    },
    Failed(String),
    Unknown {
        last_seen: Option<u64>,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
pub enum Progress {
    ObserveAgain,
    VerifyRecipient,
    Ready,
    Running,
    AwaitStop { acknowledged_at: Option<u64> },
    Stopped { at: u64, staged: bool },
    Delivered(Evidence),
    Failed(String),
    Unknown { last_seen: Option<u64> },
}

impl Handoff {
    fn goal(&self) -> io::Result<Goal> {
        if [
            &self.source,
            &self.device,
            &self.operation,
            &self.parcel,
            &self.destination,
        ]
        .iter()
        .any(|v| v.trim().is_empty())
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Goal::new(
            &self.goal,
            self.revision,
            &self.requester,
            &format!(
                "{} handoff {} on {}. Deliver parcel {:?} to confirmed destination {:?}. \
             Observe the scene before submitting. If already accepted or uncertain, \
             query the original operation. Report only what the device confirmed.",
                self.source, self.operation, self.device, self.parcel, self.destination
            ),
        )
    }

    /// Run one model session. A final answer can still leave the handoff unresolved.
    pub async fn run<M: Model, E: Environment>(
        &self,
        model: M,
        environment: E,
    ) -> Result<Outcome, Error<M::Error>> {
        let goal = self.goal().map_err(|_| Error::InvalidInput)?;
        if environment.action().is_none_or(|a| a.name != "act") {
            return Err(Error::InvalidCall);
        }
        jeeves_runtime::run(model, environment, &goal).await
    }

    pub fn assess(
        &self,
        observation: Observation,
        receipt: Option<Evidence>,
        expires_at: u64,
    ) -> io::Result<Progress> {
        self.goal()?;
        let conflict =
            || io::Error::new(io::ErrorKind::PermissionDenied, "handoff evidence conflict");
        if receipt.is_some() && !matches!(observation, Observation::Succeeded { .. }) {
            return Err(conflict());
        }
        Ok(match observation {
            Observation::Scene {
                recipient_unverified: true,
                ..
            } => Progress::VerifyRecipient,
            Observation::Scene { ready: true, .. } => Progress::Ready,
            Observation::Scene { .. } => Progress::ObserveAgain,
            Observation::Running => Progress::Running,
            Observation::CancelRequested { acknowledged_at } => {
                Progress::AwaitStop { acknowledged_at }
            }
            Observation::Cancelled { stopped_at, staged } => Progress::Stopped {
                at: stopped_at.ok_or_else(conflict)?,
                staged: staged.ok_or_else(conflict)?,
            },
            Observation::Succeeded { last_seen } => {
                let evidence = receipt.ok_or_else(conflict)?;
                if evidence.handoff != *self
                    || evidence.at >= expires_at
                    || last_seen.is_none_or(|at| at < evidence.at || at >= expires_at)
                {
                    return Err(conflict());
                }
                Progress::Delivered(evidence)
            }
            Observation::Failed(reason) => Progress::Failed(reason),
            Observation::Unknown { last_seen } => Progress::Unknown { last_seen },
        })
    }
}
