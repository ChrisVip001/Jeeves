//! Device host assembly over the local simulator and handoff verification. No hardware entry point.
mod simulation;
pub use simulation::simulate;

use crate::handoff::{Evidence, Handoff, Observation, Progress};
use crate::{Condition, DEVICE, Grant, Report, Simulator, Source, State};
use jeeves_kernel::{Error, Model};
use jeeves_runtime::Outcome;
use std::{io, path::Path};

fn assignment(site: &Grant) -> Handoff {
    Handoff {
        source: "Simulation".into(),
        device: site.device.clone(),
        requester: site.requester.clone(),
        goal: site.goal.clone(),
        revision: site.revision,
        operation: site.operation.clone(),
        parcel: site.parcel.clone(),
        destination: site.destination.clone(),
    }
}

fn assess(site: &Grant, report: Report) -> io::Result<Progress> {
    if site.device != DEVICE
        || report.source != Source::Simulation
        || report.device != site.device
        || report.operation != site.operation
        || (report.state == State::Succeeded
            && (report.stopped_at.is_some()
                || report.staged != Some(false)
                || report.failure.is_some()))
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let observation = match report.state {
        State::Idle => Observation::Scene {
            ready: report.condition == Some(Condition::Ready),
            recipient_unverified: report.condition == Some(Condition::RecipientUnverified),
        },
        State::Running => Observation::Running,
        State::CancelRequested => Observation::CancelRequested {
            acknowledged_at: report.cancel_acknowledged_at,
        },
        State::Cancelled => Observation::Cancelled {
            stopped_at: report.stopped_at,
            staged: report.staged,
        },
        State::Succeeded => Observation::Succeeded {
            last_seen: report.last_seen,
        },
        State::Failed => Observation::Failed(report.failure.unwrap_or_default()),
        State::Unknown => Observation::Unknown {
            last_seen: report.last_seen,
        },
    };
    let evidence = report.receipt.map(|receipt| Evidence {
        handoff: Handoff {
            source: match receipt.source {
                Source::Simulation => "Simulation".into(),
            },
            device: receipt.device,
            requester: receipt.requester,
            goal: receipt.goal,
            revision: receipt.revision,
            operation: receipt.operation,
            parcel: receipt.parcel,
            destination: receipt.destination,
        },
        at: receipt.at,
    });
    assignment(site).assess(observation, evidence, site.expires_at)
}

/// Delegating hosts pass only independently observed device reports here.
pub fn validate(site: &Grant, report: Report) -> io::Result<Option<Evidence>> {
    Ok(match assess(site, report)? {
        Progress::Delivered(evidence) => Some(evidence),
        _ => None,
    })
}

pub struct Run<E> {
    pub execution: Result<Outcome, Error<E>>,
    pub progress: Progress,
}

/// Return the observed outcome even if the model failed after submitting.
pub async fn run<M: Model>(
    model: M,
    journal: impl AsRef<Path>,
    site: &Grant,
) -> io::Result<Run<M::Error>> {
    let simulator = Simulator::open(journal, site.clone())?;
    let execution = assignment(site).run(model, simulator.clone()).await;
    let progress = assess(site, simulator.report()?)?;
    Ok(Run {
        execution,
        progress,
    })
}
