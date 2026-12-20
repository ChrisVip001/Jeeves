//! A goal may outlive its originating conversation. The existing commitment is
//! the only clock. Observations, consumption and inbox delivery commit together.
use super::{
    Account, Commitment, Follow, Receipt, Refresh, Skill, Status, Trigger, denied, invalid,
};
use jeeves_physical::protocol::Plan;
use jeeves_runtime::Goal;
use serde::{Deserialize, Serialize};
use std::io;

mod review;
pub use review::{Conflict, Feedback, Metrics};

/// The host owns workspace resolution. No absolute paths or file contents here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub workspace: String,
    pub path: String,
    pub baseline: String,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Options {
    #[serde(default)]
    pub on_change: bool,
    pub response: Option<Response>,
    pub weekly: Option<Weekly>,
}

/// An empty selection is a fixed personal reminder. For a named skill the
/// owner must have reviewed the exact version being selected.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Weekly {
    pub name: Option<String>,
    pub version: Option<u64>,
    #[serde(default)]
    pub follow: Follow,
}

/// Only the owner can attach this exact, expiring plan to a single occurrence.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Response {
    pub verify: Option<String>,
    pub draft: Option<Draft>,
    pub expires_at: i64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Draft {
    pub instruction: String,
    pub route: String,
    /// Non-secret description supplied by the host, never a credential or URL path.
    #[serde(default)]
    pub destination: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Queued,
    Running,
    Passed,
    Failed,
    Drafted,
    Blocked,
    Stale,
    Unknown,
    Cancelled,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ResultRecord {
    pub outcome: Outcome,
    pub original_exit: Option<i64>,
    pub draft_exit: Option<i64>,
    pub artifact: Option<String>,
    pub error: Option<String>,
    /// Requests admitted before transport. A crash may leave usage unknown.
    pub requests: u64,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
}

impl ResultRecord {
    fn queued() -> Self {
        Self {
            outcome: Outcome::Queued,
            original_exit: None,
            draft_exit: None,
            artifact: None,
            error: None,
            requests: 0,
            input_tokens: None,
            output_tokens: None,
        }
    }
    pub fn pending(&self) -> bool {
        matches!(self.outcome, Outcome::Queued | Outcome::Running)
    }
}

#[derive(Serialize, Deserialize)]
pub struct Work {
    pub goal: Goal,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) task: Option<String>,
    pub session: Option<String>,
    pub source: Option<Source>,
    pub checks: Vec<Check>,
    pub seen: usize,
    #[serde(default)]
    pub options: Options,
    #[serde(default)]
    pub result: Option<ResultRecord>,
    #[serde(default)]
    pub simulation: Option<Plan>,
    #[serde(default)]
    pub simulation_closed: bool,
    #[serde(default)]
    dismissed_due: Option<i64>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Finding {
    Reminder,
    Same,
    Changed,
    Unavailable,
}

#[derive(Serialize, Deserialize)]
pub struct Check {
    pub revision: u64,
    pub due_at: i64,
    pub at: i64,
    pub before: Option<String>,
    pub observed: Option<String>,
    pub finding: Finding,
    pub notice: Option<String>,
    #[serde(default)]
    pub arrival: bool,
    #[serde(default)]
    pub skill_version: Option<u64>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub feedback: Option<Feedback>,
    /// Additional weekly occurrences folded into this check by the scheduler.
    #[serde(default)]
    pub merged: u64,
}

impl Check {
    fn post(&mut self, id: &str, item: &Commitment, inbox: &mut Vec<Receipt>) {
        if self.finding == Finding::Same {
            return;
        }
        let key = format!("notice-{}", inbox.len() + 1);
        let text = self.message.as_ref().unwrap_or(&item.goal);
        inbox.push(Receipt {
            id: key.clone(),
            commitment: id.into(),
            revision: self.revision,
            due_at: self.due_at,
            at: self.at,
            skill_version: self.skill_version,
            message: match self.finding {
                Finding::Changed => format!("Changed · {text}"),
                Finding::Unavailable => format!("Check failed · {text}"),
                _ => text.clone(),
            },
        });
        self.notice = Some(key);
    }
}

impl Work {
    /// Append the comparison to the same history. It never dispatches a
    /// second response or changes the version approved for handoff.
    pub fn arrival(&mut self, revision: u64, now: i64, observed: Option<String>) -> io::Result<()> {
        let plan = self.simulation.as_ref().ok_or_else(denied)?;
        if self.simulation_closed || self.checks.iter().any(|check| check.arrival) {
            return Err(denied());
        }
        let finding = match &observed {
            Some(value) if *value == plan.input_ref => Finding::Same,
            Some(_) => Finding::Changed,
            None => Finding::Unavailable,
        };
        self.checks.push(Check {
            revision,
            due_at: now,
            at: now,
            before: Some(plan.input_ref.clone()),
            observed,
            finding,
            notice: None,
            arrival: true,
            skill_version: None,
            message: Some(format!("Simulated arrival · {}", self.goal.text)),
            feedback: None,
            merged: 0,
        });
        Ok(())
    }

    fn matches_plan(&self) -> bool {
        self.simulation.as_ref().is_none_or(|plan| {
            plan.owner == self.goal.owner
                && plan.goal_id == self.goal.id
                && plan.goal_revision == self.goal.revision
                && self
                    .checks
                    .iter()
                    .rev()
                    .find(|c| !c.arrival)
                    .and_then(|c| c.observed.as_ref())
                    == Some(&plan.input_ref)
        })
    }

    pub fn active(&self, item: &Commitment) -> bool {
        !matches!(item.status, Status::Delivered | Status::Revoked)
            || self.result.as_ref().is_some_and(ResultRecord::pending)
            || (self.simulation.is_some() && !self.simulation_closed)
    }

    pub fn unread(&self) -> bool {
        self.checks
            .iter()
            .skip(self.seen)
            .any(|c| c.notice.is_some())
    }
}

#[derive(Deserialize)]
#[serde(tag = "edit", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    Pause,
    Revoke,
    Seen {
        through: usize,
    },
    Reschedule {
        due_at: i64,
    },
    Approve {
        version: u64,
    },
    Dismiss {
        due_at: i64,
    },
    Feedback {
        index: usize,
        value: Option<Feedback>,
    },
}

impl super::Overview {
    fn running_response(&self, id: &str, revision: u64, now: i64) -> io::Result<&Work> {
        let item = self.commitments.get(id).ok_or_else(denied)?;
        let work = self.work.get(id).ok_or_else(denied)?;
        if item.revision != revision
            || item.status != Status::Delivered
            || item.revoked_at.is_some()
            || work.goal.owner != self.owner
            || work.goal.id != id
            || now < self.now
            || work
                .checks
                .last()
                .is_none_or(|c| c.revision != revision || c.finding != Finding::Changed)
            || !work
                .result
                .as_ref()
                .is_some_and(|r| r.outcome == Outcome::Running)
            || work
                .options
                .response
                .as_ref()
                .is_none_or(|plan| now >= plan.expires_at)
            || self.policy.next_wake(now, now)? != now
        {
            return Err(denied());
        }
        Ok(work)
    }
}

impl Account {
    pub fn follow(
        &self,
        goal: Goal,
        session: Option<String>,
        source: Option<Source>,
        options: Options,
        due_at: i64,
        now: i64,
    ) -> io::Result<()> {
        goal.validate()?;
        if goal.owner != self.owner()
            || goal.revision != 1
            || (source.is_some() && session.is_none())
            || ((options.on_change || options.response.is_some()) && source.is_none())
        {
            return Err(denied());
        }
        if options.weekly.is_some() && (options.on_change || options.response.is_some()) {
            return Err(invalid(
                "Weekly follow-ups support scheduled reminders and comparisons only.",
            ));
        }
        let id = goal.id.clone();
        self.change(now, Refresh::Item(&id), |state| {
            let (name, trigger) = match &options.weekly {
                None => (&id, Trigger::Reminder),
                Some(weekly) => {
                    let (name, approved) = match (&weekly.name, weekly.version, weekly.follow) {
                        (Some(name), Some(v), _) => (name, state.skill_version(name, v)?.clone()),
                        (None, None, Follow::Pinned) => (
                            &id,
                            Skill {
                                version: goal.revision,
                                message: goal.text.clone(),
                                requires: Default::default(),
                            },
                        ),
                        _ => return Err(invalid("Review the current weekly skill version.")),
                    };
                    (
                        name,
                        Trigger::Weekly {
                            approved,
                            follow: weekly.follow,
                        },
                    )
                }
            };
            state.create(&id, &goal.text, name, due_at, trigger)?;
            state.work.insert(
                id.clone(),
                Work {
                    goal,
                    task: None,
                    session,
                    source,
                    checks: vec![],
                    seen: 0,
                    options,
                    result: None,
                    simulation: None,
                    simulation_closed: false,

                    dismissed_due: None,
                },
            );
            Ok(())
        })
    }

    pub fn change_work(&self, id: &str, revision: u64, change: Change, now: i64) -> io::Result<()> {
        self.change(now, Refresh::Item(id), |state| {
            if matches!(change, Change::Dismiss { .. })
                && !state
                    .conflicts()
                    .iter()
                    .any(|group| group.ids.iter().any(|key| key == id))
            {
                return Err(invalid("This overlap no longer exists."));
            }
            let work = state.work.get_mut(id).ok_or_else(denied)?;
            let item = state.commitments.get_mut(id).ok_or_else(denied)?;
            if item.revision != revision {
                return Err(invalid("This follow-up changed. Refresh and try again."));
            }
            if let Some(result) = work.result.as_mut().filter(|r| r.pending()) {
                if !matches!(change, Change::Revoke) || item.revoked_at.is_some() {
                    return Err(invalid("A follow-up action is in progress."));
                }
                if result.outcome == Outcome::Queued {
                    result.outcome = Outcome::Cancelled;
                }
                item.status = Status::Revoked;
                item.revoked_at = Some(now);
                item.revision += 1;
                return Ok(());
            }
            if let Change::Seen { through } = change {
                if through > work.checks.len() {
                    return Err(invalid("Unknown check."));
                }
                work.seen = work.seen.max(through);
                return Ok(());
            }
            if let Change::Feedback { index, value } = change {
                let check = work
                    .checks
                    .get_mut(index)
                    .ok_or_else(|| invalid("Unknown check."))?;
                if matches!(value, Some(Feedback::Unnecessary)) && check.notice.is_none() {
                    return Err(invalid("No notification for this check."));
                }
                check.feedback = value;
                item.revision += 1;
                return Ok(());
            }
            if matches!(item.status, Status::Delivered | Status::Revoked) {
                return Err(invalid("This follow-up is closed."));
            }
            match change {
                Change::Pause => {
                    item.status = Status::Paused;
                    work.dismissed_due = None;
                }
                Change::Revoke => {
                    item.status = Status::Revoked;
                    item.revoked_at = Some(now);
                }
                Change::Reschedule { due_at } => {
                    work.dismissed_due = None;
                    if work
                        .options
                        .response
                        .as_ref()
                        .is_some_and(|a| a.expires_at <= due_at)
                    {
                        return Err(invalid(
                            "Beyond the approved expiry. Create a new follow-up.",
                        ));
                    }
                    return item.replan(revision, due_at, now);
                }
                Change::Approve { version } => {
                    let Trigger::Weekly {
                        approved,
                        follow: Follow::Live,
                    } = &mut item.trigger
                    else {
                        return Err(denied());
                    };
                    if item.status != Status::NeedsApproval {
                        return Err(denied());
                    }
                    *approved = state
                        .skills
                        .get(&item.source)
                        .filter(|s| s.version == version)
                        .ok_or_else(denied)?
                        .clone();
                    work.options.weekly.as_mut().ok_or_else(denied)?.version = Some(version);
                }
                Change::Dismiss { due_at } => {
                    if due_at != item.due_at {
                        return Err(invalid("This occurrence has already changed."));
                    }
                    work.dismissed_due = Some(due_at);
                }
                Change::Seen { .. } | Change::Feedback { .. } => unreachable!(),
            }
            item.revision += 1;
            Ok(())
        })
    }

    /// Serialize the owner-side link with schedule changes. The host checks
    /// device evidence and never replays an uncertain dispatch. Only the
    /// original operation can be reconciled after closing or withdrawal.
    pub fn with_simulation<T>(
        &self,
        id: &str,
        revision: u64,
        apply: impl FnOnce(&mut Work) -> io::Result<T>,
    ) -> io::Result<T> {
        self.store.update(|state| {
            self.check_owner(state)?;
            let item = state.commitments.get(id).ok_or_else(denied)?;
            let work = state.work.get_mut(id).ok_or_else(denied)?;
            if item.revision != revision
                || work.goal.id != id
                || work.goal.owner != self.owner()
                || !work.matches_plan()
                || (work.simulation.is_none()
                    && (item.status != Status::Delivered
                        || item.revoked_at.is_some()
                        || work.source.is_none()
                        || !matches!(item.trigger, Trigger::Reminder)
                        || work.result.as_ref().is_some_and(ResultRecord::pending)))
            {
                return Err(denied());
            }
            let prior = work.simulation.clone();
            let closed = work.simulation_closed;
            let count = work.checks.len();
            let result = apply(work)?;
            if prior.is_some() && prior != work.simulation
                || (closed && !work.simulation_closed)
                || !work.matches_plan()
            {
                return Err(denied());
            }
            if let Some(check) = work.checks.get_mut(count) {
                if !check.arrival || !work.simulation_closed || closed || check.revision != revision
                {
                    return Err(denied());
                }
                check.post(id, item, &mut state.inbox);
            }
            Ok(result)
        })
    }

    /// A second live service must leave the first service's running jobs alone.
    pub fn response_fence(&self) -> io::Result<std::fs::File> {
        self.store.dispatch_fence()
    }

    /// Re-read this grant under the owner's lock. The callback may only perform
    /// bounded local reads. No lock is held across an async command or request.
    pub fn response_input<T>(
        &self,
        id: &str,
        revision: u64,
        now: i64,
        read: impl FnOnce(&str, &Source) -> io::Result<T>,
    ) -> io::Result<T> {
        self.store.inspect(|state| {
            self.check_owner(state)?;
            let work = state.running_response(id, revision, now)?;
            read(
                work.session.as_deref().ok_or_else(denied)?,
                work.source.as_ref().ok_or_else(denied)?,
            )
        })
    }

    /// Consume the single approved model request before transport. The
    /// reservation survives an interrupted send, including a lost response.
    pub fn admit_draft(&self, id: &str, revision: u64, now: i64) -> io::Result<()> {
        self.change(now, Refresh::None, |state| {
            let work = state.running_response(id, revision, now)?;
            if work
                .options
                .response
                .as_ref()
                .is_none_or(|plan| plan.draft.is_none())
            {
                return Err(denied());
            }
            let record = state
                .work
                .get_mut(id)
                .and_then(|w| w.result.as_mut())
                .ok_or_else(denied)?;
            if record.requests != 0 {
                return Err(denied());
            }
            record.requests = 1;
            Ok(())
        })
    }

    /// Only a newly claimed job can dispatch. A lost worker leaves a running
    /// record for reconciliation, never another attempt.
    pub fn claim_response(&self, id: &str, revision: u64) -> io::Result<bool> {
        self.store.update(|state| {
            self.check_owner(state)?;
            let item = state.commitments.get(id).ok_or_else(denied)?;
            let work = state.work.get_mut(id).ok_or_else(denied)?;
            let Some(result) = work.result.as_mut() else {
                return Ok(false);
            };
            if item.revision != revision
                || item.revoked_at.is_some()
                || result.outcome != Outcome::Queued
            {
                return Ok(false);
            }
            result.outcome = Outcome::Running;
            Ok(true)
        })
    }

    pub fn finish_response(
        &self,
        id: &str,
        revision: u64,
        mut result: ResultRecord,
    ) -> io::Result<()> {
        self.store.update(|state| {
            self.check_owner(state)?;
            let item = state.commitments.get(id).ok_or_else(denied)?;
            let work = state.work.get_mut(id).ok_or_else(denied)?;
            let running = work
                .result
                .as_ref()
                .filter(|r| r.outcome == Outcome::Running)
                .ok_or_else(denied)?;
            if result.pending() || work.checks.last().is_none_or(|c| c.revision != revision) {
                return Err(denied());
            }
            result.requests = running.requests;
            if item.revoked_at.is_some() || item.revision != revision {
                result.artifact = None;
                if result.outcome != Outcome::Unknown {
                    result.outcome = Outcome::Cancelled;
                }
            }
            work.result = Some(result);
            Ok(())
        })
    }

    /// Probe a change event without rewriting the whole account for an
    /// unchanged file. The actual check repeats under the lock.
    pub fn file_event(
        &self,
        id: &str,
        revision: u64,
        now: i64,
        observe: impl FnOnce(&str, &Source) -> io::Result<String>,
    ) -> io::Result<bool> {
        self.store.inspect(|state| {
            self.check_owner(state)?;
            let item = state.commitments.get(id).ok_or_else(denied)?;
            let work = state.work.get(id).ok_or_else(denied)?;
            if !work.options.on_change
                || item.status != Status::Waiting
                || item.revision != revision
                || item.revoked_at.is_some()
                || now < state.now
                || state.policy.next_wake(now, now)? != now
            {
                return Ok(false);
            }
            let source = work.source.as_ref().ok_or_else(denied)?;
            Ok(
                !observe(work.session.as_deref().ok_or_else(denied)?, source)
                    .is_ok_and(|current| current == source.baseline),
            )
        })
    }

    /// Recheck the exact occurrence while holding the owner's lock. Only a
    /// bounded, read-only observation belongs here. No network or execution.
    pub fn check_work(
        &self,
        id: &str,
        revision: u64,
        due: i64,
        now: i64,
        observe: impl FnOnce(&str, &Source) -> io::Result<String>,
    ) -> io::Result<bool> {
        let mut checked = false;
        self.change(now, Refresh::Item(id), |state| {
            let work = state.work.get_mut(id).ok_or_else(denied)?;
            let item = state.commitments.get_mut(id).ok_or_else(denied)?;
            if item.revision != revision
                || item.due_at != due
                || item.revoked_at.is_some()
                || item.status != Status::Waiting
                || work.goal.owner != state.owner
            {
                return Ok(());
            }
            let Some(cadence) = item.cadence() else {
                return Ok(());
            };
            let scheduled = if work.options.on_change {
                due.min(now)
            } else {
                due
            };
            let Some(wake) = state.policy.due(now, [((), scheduled, cadence)])?.pop() else {
                return Ok(());
            };
            let skill = item.skill(&state.skills);
            if matches!(item.trigger, Trigger::Weekly { .. }) && skill.is_none() {
                return Err(denied());
            }
            let skill_version = skill.map(|s| s.version);
            let message = skill.map(|s| s.message.clone());
            let before = work.source.as_ref().map(|s| s.baseline.clone());
            let mut observed = None;
            let finding = if let Some(source) = &mut work.source {
                match observe(work.session.as_deref().ok_or_else(denied)?, source) {
                    Ok(version) => {
                        let same = version == source.baseline;
                        observed = Some(version.clone());
                        source.baseline = version;
                        if same {
                            Finding::Same
                        } else {
                            Finding::Changed
                        }
                    }
                    Err(_) => Finding::Unavailable,
                }
            } else {
                Finding::Reminder
            };
            if work.options.on_change && finding == Finding::Same && due > now {
                return Ok(());
            }
            if finding == Finding::Changed && work.options.response.is_some() {
                work.result = Some(ResultRecord::queued());
            }
            let mut check = Check {
                revision,
                due_at: due,
                at: now,
                before,
                observed,
                finding,
                notice: None,
                arrival: false,
                skill_version,
                message,
                feedback: None,
                merged: wake.next_due.map_or(0, |next| {
                    (next.abs_diff(due) / (7 * 1440)).saturating_sub(1)
                }),
            };
            check.post(id, item, &mut state.inbox);
            work.checks.push(check);
            work.dismissed_due = None;
            if finding == Finding::Unavailable {
                item.status = Status::Paused;
                item.revision += 1;
            } else if let Some(next) = wake.next_due {
                item.due_at = next;
            } else {
                item.status = Status::Delivered;
            }
            checked = true;
            Ok(())
        })?;
        Ok(checked)
    }
}
