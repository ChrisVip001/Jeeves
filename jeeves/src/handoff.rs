//! Bind an authenticated owner action to one optional, simulation-only host.
//! The device never receives a transcript, local path or file contents.
use crate::commitments::work::Work;
use crate::followups::minute;
use crate::identity::validate_id;
use crate::workbench::{GeneralHost, invalid, now_ms};
use jeeves_physical::device::simulate;
use jeeves_physical::protocol::{Command, Plan, Report, Status};
use serde::Deserialize;
use serde_json::Value;
use std::{io, path::PathBuf};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Action {
    id: String,
    revision: u64,
    command: Command,
    operation: Option<String>,
    approval: Option<Approval>,
    observation: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Approval {
    version: String,
    parcel: String,
    destination: String,
    expires_unix: u64,
}

impl GeneralHost {
    fn observed_input(&self, work: &Work) -> io::Result<String> {
        let source = work
            .source
            .as_ref()
            .ok_or_else(|| invalid("File required."))?;
        let session = work
            .session
            .as_deref()
            .ok_or_else(|| invalid("Conversation required."))?;
        Ok(self
            .selected(session, &source.path, Some(&source.workspace))?
            .baseline)
    }

    pub(crate) fn handoff_report(&self, plan: &Plan) -> io::Result<Report> {
        let report = simulate(&self.handoff_root(), plan, Command::View)?;
        if report.operation != plan.operation {
            return Err(invalid("Operation mismatch. Query the original operation."));
        }
        Ok(report)
    }

    fn handoff_root(&self) -> PathBuf {
        self.home().join("personal/simulation")
    }

    pub(crate) fn simulate_handoff(&self, body: Value) -> io::Result<()> {
        let request = serde_json::from_value(body).map_err(|e| invalid(e.to_string()))?;
        let root = self.handoff_root();
        let Action {
            id,
            revision,
            command,
            operation,
            approval,
            observation,
        } = request;
        validate_id(&id)?;
        let owner = self.owner_account()?;
        let now = now_ms() / 1000;
        let op = if let Some(a) = approval {
            if command != Command::Observe
                || operation.is_some()
                || observation.is_some()
                || !(now + 1..=now + 86400).contains(&a.expires_unix)
                || [&a.parcel, &a.destination].iter().any(|s| {
                    s.trim().is_empty() || s.len() > 256 || s.chars().any(char::is_control)
                })
            {
                return Err(invalid(
                    "Review the parcel, destination and expiry within 24 hours.",
                ));
            }
            // Serialize with deletion and save the immutable link before touching
            // the device. An interrupted observation can be refreshed explicitly.
            let _guard = self.ownership_lock().map_err(io::Error::other)?;
            owner.with_simulation(&id, revision, |work| {
                if work.simulation.is_some()
                    || work.checks.last().and_then(|c| c.observed.as_ref()) != Some(&a.version)
                    || self.observed_input(work)? != a.version
                {
                    return Err(invalid("Review the current file version and operation."));
                }
                let op = format!("sim-{id}-{}", now_ms());
                work.simulation = Some(Plan {
                    owner: work.goal.owner.clone(),
                    goal_id: id.clone(),
                    goal_revision: work.goal.revision,
                    operation: op.clone(),
                    input_ref: a.version,
                    parcel: a.parcel,
                    destination: a.destination,
                    expires_unix: a.expires_unix,
                });
                Ok(op)
            })?
        } else {
            operation.ok_or_else(|| invalid("Original operation ID required."))?
        };
        owner.with_simulation(&id, revision, |work| {
            let plan = work
                .simulation
                .as_ref()
                .filter(|p| p.operation == op)
                .ok_or_else(|| invalid("Unknown operation."))?;
            if work.simulation_closed || command == Command::View {
                return Err(invalid("This handoff is closed or read-only."));
            }
            if command == Command::Submit {
                let current = self.handoff_report(plan)?;
                if current.status != Status::Ready
                    || current.withdrawn
                    || now_ms() / 1000 >= plan.expires_unix
                    || observation.is_none()
                    || observation != current.observation
                    || plan.input_ref != self.observed_input(work)?
                {
                    return Err(invalid(
                        "Observation or file changed. Review before submitting.",
                    ));
                }
            }
            let report = simulate(&root, plan, command)?;
            if report.operation != op {
                return Err(invalid("Operation mismatch. Query the original operation."));
            }
            if report.status == Status::Delivered {
                if report.receipt.is_none() {
                    return Err(invalid("Missing device receipt."));
                }
                if !report.withdrawn && now_ms() / 1000 < plan.expires_unix {
                    let observed = self.observed_input(work).ok();
                    work.arrival(revision, minute(), observed)?;
                }
            }
            work.simulation_closed = matches!(
                report.status,
                Status::Delivered | Status::Failed | Status::Stopped | Status::Withdrawn
            );
            Ok(())
        })
    }
}
