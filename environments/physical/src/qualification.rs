//! Offline review records only. This package has no physical device adapter.
use jeeves_runtime::Store;
use serde::{Deserialize, Serialize};
use std::{io, path::Path};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Site {
    pub device: String,
    pub device_version: String,
    pub site: String,
    pub scope: String,
    pub policy_version: String,
    pub control_version: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Review {
    pub assessed: Site,
    pub independent_stop: String,
    pub takeover_owner: String,
    pub site_authorization: String,
    pub field_evidence: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lockout {
    MissingReview,
    Reassess,
    Incomplete,
    Simulation,
    HardwareDisabled,
}

/// No record, including a complete one, can turn on hardware in this build.
pub fn lockout(current: &Site, record: Option<&Review>) -> Lockout {
    let Some(record) = record else {
        return Lockout::MissingReview;
    };
    if current != &record.assessed {
        return Lockout::Reassess;
    }
    let fields = [
        &current.device,
        &current.device_version,
        &current.site,
        &current.scope,
        &current.policy_version,
        &current.control_version,
        &record.independent_stop,
        &record.takeover_owner,
        &record.site_authorization,
        &record.field_evidence,
    ];
    if fields.iter().any(|v| v.trim().is_empty()) {
        return Lockout::Incomplete;
    }
    if fields.iter().any(|v| v.trim().starts_with("sim://")) {
        return Lockout::Simulation;
    }
    Lockout::HardwareDisabled
}

/// Store reviewed evidence references separately from simulator and product data.
/// The latest review for the device supersedes previous site and control versions.
pub struct Archive(Store<Vec<Review>>);

impl Archive {
    pub fn open(file: impl AsRef<Path>) -> io::Result<Self> {
        Store::open(file).map(Self)
    }
    pub fn record(&self, current: &Site, review: Review) -> io::Result<Lockout> {
        let status = lockout(current, Some(&review));
        if status != Lockout::HardwareDisabled {
            return Ok(status);
        }
        self.0.update(|reviews| {
            if let Some(prior) = reviews
                .iter()
                .find(|r| r.field_evidence == review.field_evidence)
            {
                if prior != &review {
                    return Err(io::Error::other("conflicting field evidence reference"));
                }
            } else {
                reviews.push(review);
            }
            Ok(lockout(
                current,
                reviews
                    .iter()
                    .rev()
                    .find(|r| r.assessed.device == current.device),
            ))
        })
    }
    pub fn status(&self, current: &Site) -> io::Result<Lockout> {
        let reviews = self.0.read()?;
        Ok(lockout(
            current,
            reviews
                .iter()
                .rev()
                .find(|r| r.assessed.device == current.device),
        ))
    }
}
