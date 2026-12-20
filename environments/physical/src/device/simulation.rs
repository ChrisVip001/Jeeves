//! One operating journal per simulated handoff. No device URL, credentials,
//! arbitrary input or receiver-supplied success flag comes from the client.
use super::assess;
use crate::handoff::Progress;
use crate::protocol::{Command, Plan, Report, Status};
use crate::{Condition, DEVICE, Grant, Reading, Report as Observation, Simulator, State};
use jeeves_runtime::Delegation;
use jeeves_runtime::{Intent, Journal, Lease, Phase, Receipt, Scope, Store};
use serde::{Deserialize, Serialize};
use std::{
    io,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

const ACTION: &str = "simulation.handoff.v1";

#[cfg(test)]
mod tests;

fn denied() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "Invalid or inactive simulation grant.",
    )
}

struct Binding {
    grant: Grant,
    scope: Scope,
    intent: Intent,
    message: Delegation,
}

impl Binding {
    fn new(plan: &Plan) -> io::Result<Self> {
        if !(1..=128).contains(&plan.operation.len())
            || !plan
                .operation
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
            || [
                &plan.owner,
                &plan.goal_id,
                &plan.input_ref,
                &plan.parcel,
                &plan.destination,
            ]
            .iter()
            .any(|s| s.trim().is_empty() || s.len() > 512 || s.chars().any(char::is_control))
        {
            return Err(denied());
        }
        let mut grant = Grant::new(
            &plan.owner,
            &plan.goal_id,
            &plan.operation,
            &plan.parcel,
            &plan.destination,
            plan.expires_unix,
        );
        grant.revision = plan.goal_revision;
        let scope = Scope {
            owner: plan.owner.clone(),
            run: plan.operation.clone(),
            goal_id: plan.goal_id.clone(),
            goal_revision: plan.goal_revision,
            source: plan.input_ref.clone(),
            grant: format!("{ACTION}/{}", plan.operation),
            expires_unix: plan.expires_unix,
        };
        let intent = scope.intent(&plan.operation, DEVICE, &serde_json::to_vec(&grant)?);
        let message = Delegation {
            id: plan.operation.clone(),
            goal_id: plan.goal_id.clone(),
            goal_revision: plan.goal_revision,
            parent_run: scope.run.clone(),
            sender: plan.owner.clone(),
            recipient: DEVICE.into(),
            action: ACTION.into(),
            task: "Observe and hand off the approved parcel in the simulator.".into(),
            acceptance: "A matching simulated receiver receipt.".into(),
            input_ref: intent.digest.clone(),
            grant_ref: scope.grant.clone(),
            expires_unix: scope.expires_unix,
            reply_to: plan.operation.clone(),
        };
        message.validate()?;
        Ok(Self {
            grant,
            scope,
            intent,
            message,
        })
    }
}

// Keep the exact observation shown to the user, never a second completion bit.
// A missing report after dispatch means only an explicit query may recover it.
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    /// Cancellation may race the first observation before a grant even exists.
    unopened: Option<Intent>,
    reading: Option<Reading>,
    report: Option<Observation>,
    submissions: u64,
    queries: u64,
    withdrawn: bool,
}

impl Snapshot {
    fn project(&self, binding: &Binding, phase: &Phase) -> io::Result<Report> {
        let status = if self.unopened.is_some() {
            Status::Withdrawn
        } else if let Some(report) = self.report.clone() {
            if (!matches!(report.state, State::Idle | State::Unknown)
                && matches!(phase, Phase::Authorized | Phase::Prepared))
                || (matches!(phase, Phase::Confirmed(_)) && report.state != State::Succeeded)
            {
                return Err(denied());
            }
            match assess(&binding.grant, report)? {
                Progress::Ready | Progress::ObserveAgain | Progress::VerifyRecipient
                    if self.withdrawn =>
                {
                    Status::Withdrawn
                }
                Progress::Ready | Progress::ObserveAgain | Progress::VerifyRecipient
                    if matches!(phase, Phase::Unknown | Phase::Confirmed(_)) =>
                {
                    Status::Unknown
                }
                Progress::Ready if self.reading.is_some() => Status::Ready,
                Progress::Ready | Progress::ObserveAgain | Progress::VerifyRecipient => {
                    Status::ObserveAgain
                }
                Progress::Running => Status::Running,
                Progress::AwaitStop {
                    acknowledged_at: None,
                } => Status::CancelRequested,
                Progress::AwaitStop {
                    acknowledged_at: Some(_),
                } => Status::Acknowledged,
                Progress::Stopped { .. } => Status::Stopped,
                Progress::Delivered(_) => Status::Delivered,
                Progress::Failed(_) => Status::Failed,
                Progress::Unknown { .. } => Status::Unknown,
            }
        } else {
            Status::Unknown
        };
        let raw = self.report.as_ref();
        let receipt = raw
            .and_then(|r| r.receipt.as_ref())
            .map(|r| format!("{} / {} @ {}", r.device, r.operation, r.at));
        if let Phase::Confirmed(saved) = phase
            && raw.is_some()
            && (saved.intent != binding.intent || Some(&saved.evidence) != receipt.as_ref())
        {
            return Err(denied());
        }
        Ok(Report {
            operation: binding.intent.id.clone(),
            status,
            observation: self.reading.as_ref().map(|r| r.observation.clone()),
            receipt,
            staged: raw.and_then(|r| r.staged),
            failure: raw.and_then(|r| r.failure.clone()),
            submissions: self.submissions,
            queries: self.queries,
            withdrawn: self.withdrawn,
        })
    }
}

fn permitted(command: Command, last: &Report) -> bool {
    use Command::*;
    use Status::{Acknowledged, CancelRequested, ObserveAgain, Ready, Running, Unknown};
    match command {
        Observe => matches!(last.status, ObserveAgain | Ready),
        Submit => last.status == Ready,
        Stage => last.status == Running && last.staged == Some(false),
        Arrive | LoseReceipt => matches!(last.status, Running | CancelRequested | Acknowledged),
        Disconnect | MoveParcel => matches!(
            last.status,
            ObserveAgain | Ready | Running | CancelRequested | Acknowledged
        ),
        ResetScene => matches!(last.status, ObserveAgain | Ready),
        Reconnect => last.status == Unknown,
        Cancel => matches!(last.status, Running | CancelRequested | Acknowledged),
        Acknowledge | Stop => matches!(last.status, CancelRequested | Acknowledged),
        Query | View | Withdraw => true,
    }
}

fn submit(
    lease: &Lease<'_>,
    binding: &Binding,
    device: &Simulator,
    reading: &Reading,
) -> io::Result<Observation> {
    let intent = &binding.intent;
    if lease.prepare(intent)? != Phase::Prepared {
        return Err(denied());
    }
    let mut accepted = None;
    lease.resolve(
        intent,
        || {
            accepted = Some(device.submit(reading)?);
            // The simulated receiver has only accepted the request. Keep the
            // effect pending until the independently observed receipt arrives.
            Ok(None)
        },
        || Err(denied()),
    )?;
    accepted.ok_or_else(denied)
}

fn dispatch(
    command: Command,
    device: &Simulator,
    snapshot: &mut Snapshot,
    binding: &Binding,
    journal: &Journal,
    lease: Option<&Lease<'_>>,
) -> io::Result<Observation> {
    use Command::*;
    let op = &binding.intent.id;
    match command {
        View => return Err(denied()),
        Observe => {
            device.advance(1)?;
            snapshot.reading = Some(device.observe(op)?);
        }
        Submit => {
            return submit(
                lease.ok_or_else(denied)?,
                binding,
                device,
                snapshot.reading.as_ref().ok_or_else(denied)?,
            );
        }
        Arrive | LoseReceipt => return device.finish(op, command == LoseReceipt),
        Query => return device.result(op),
        Cancel => return device.cancel(op),
        Stop => return device.confirm_stop(op),
        Withdraw => {
            journal.withdraw(&binding.scope, &binding.message.id)?;
            device.revoke_action()?;
            snapshot.withdrawn = true;
        }
        Acknowledge => device.acknowledge_cancel(op)?,
        Disconnect | Reconnect => device.set_online(command == Reconnect)?,
        MoveParcel => device.set_condition(Condition::Moved)?,
        ResetScene => device.set_condition(Condition::Ready)?,
        Stage => device.stage(op)?,
    }
    device.report()
}

/// The caller holds the authenticated owner's lock and supplies its private
/// simulation directory. A view does not open the simulator or poll a receiver.
pub fn simulate(root: &Path, plan: &Plan, command: Command) -> io::Result<Report> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_secs();
    operate(root, plan, command, now)
}

fn operate(root: &Path, plan: &Plan, command: Command, now: u64) -> io::Result<Report> {
    use Command::*;
    let binding = Binding::new(plan)?;
    let op = &plan.operation;
    let dir = root.join(op);
    let path = dir.join("grant.json");
    let world = dir.join("world.json");
    let cache = dir.join("observation.json");
    if !matches!(command, Observe | Withdraw) && !cache.try_exists()? {
        return Err(io::ErrorKind::NotFound.into());
    }
    let snapshots = Store::<Snapshot>::open(cache)?;
    let _guard = (command != View)
        .then(|| snapshots.dispatch_fence())
        .transpose()?;
    let mut snapshot = snapshots.read()?;
    if let Some(intent) = &snapshot.unopened {
        if intent != &binding.intent || !matches!(command, View | Withdraw) {
            return Err(denied());
        }
        return snapshot.project(&binding, &Phase::Authorized);
    }
    let scope = &binding.scope;
    let journal = Journal::open(&path)?;
    let new = !path.try_exists()?;
    let phase = if new {
        if world.try_exists()? || snapshot.report.is_some() || snapshot.submissions > 0 {
            return Err(denied());
        }
        if command == Withdraw {
            snapshot.withdrawn = true;
            snapshot.unopened = Some(binding.intent.clone());
            let result = snapshot.project(&binding, &Phase::Authorized)?;
            snapshots.update(|latest| {
                *latest = snapshot;
                Ok(())
            })?;
            return Ok(result);
        }
        if command != Observe {
            return Err(denied());
        }
        Phase::Authorized
    } else {
        journal.inspect(scope, &binding.intent)?
    };
    if phase != Phase::Authorized && !world.try_exists()? {
        return Err(io::ErrorKind::NotFound.into());
    }
    if command == View {
        return snapshot.project(&binding, &phase);
    }
    // Opening the grant may have succeeded just before a crash during the
    // first observation. Only an untouched grant can repeat that observation.
    let opening = command == Observe && phase == Phase::Authorized && snapshot.report.is_none();
    if !opening && !permitted(command, &snapshot.project(&binding, &phase)?) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Unavailable in this state. Query the original operation.",
        ));
    }
    // UTC controls authorization. The simulator's independent virtual clock
    // only advances on fixture events. Stopping and inspecting the original
    // operation remain available even when no further handoff is authorized.
    let lease = if new {
        Some(journal.delegate(
            scope,
            std::slice::from_ref(&binding.intent),
            std::slice::from_ref(&binding.message),
        )?)
    } else if now < plan.expires_unix && !snapshot.withdrawn {
        Some(journal.takeover(scope)?)
    } else {
        None
    };
    let control = matches!(
        command,
        Query | Reconnect | Withdraw | Cancel | Acknowledge | Stop
    );
    if let Some(lease) = &lease {
        let check = lease.receive(&binding.message, DEVICE, ACTION, |digest| {
            if digest != binding.intent.digest {
                return Err(denied());
            }
            Ok(())
        });
        match check {
            // A withdrawal may have committed just before an interruption.
            // Keep stop and reconciliation available but never restore authority.
            Err(e) if control && e.kind() == io::ErrorKind::PermissionDenied => {
                snapshot.withdrawn = true
            }
            other => other?,
        }
    } else if !control {
        return Err(denied());
    }
    let device = Simulator::open(world, binding.grant.clone())?;
    snapshots.update(|saved| {
        saved.report = None;
        Ok(())
    })?;
    let observation = dispatch(
        command,
        &device,
        &mut snapshot,
        &binding,
        &journal,
        lease.as_ref(),
    )?;
    if observation.state != State::Idle || observation.condition.is_none() || snapshot.withdrawn {
        snapshot.reading = None;
    }
    let counts = device.counts()?;
    snapshot.submissions = counts.submissions;
    snapshot.queries = counts.queries;
    // Reconnecting alone cannot settle uncertainty, including a crash between
    // receiving an operation result and publishing the observation.
    snapshot.report = (command != Reconnect).then_some(observation);
    let phase = journal.inspect(scope, &binding.intent)?;
    let result = snapshot.project(&binding, &phase)?;
    if result.status == Status::Delivered
        && phase == Phase::Unknown
        && !snapshot.withdrawn
        && let Some(lease) = lease
    {
        let receipt = Receipt {
            intent: binding.intent.clone(),
            evidence: result.receipt.clone().ok_or_else(denied)?,
        };
        lease.resolve(&binding.intent, || Err(denied()), || Ok(Some(receipt)))?;
    }
    snapshots.update(|latest| {
        *latest = snapshot;
        Ok(())
    })?;
    Ok(result)
}
