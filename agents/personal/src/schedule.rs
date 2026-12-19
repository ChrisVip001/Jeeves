use super::{Overview, Personal, Policy, Refresh, denied, invalid, required};
use agent_runtime::scheduler::Cadence;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
/// A declarative reminder. No code, implicit grants or external actions.
#[derive(Clone, Serialize, Deserialize)]
pub struct Skill {
    pub version: u64,
    pub message: String,
    pub requires: BTreeSet<String>,
}
#[derive(Clone, Copy, Serialize, Deserialize)]
pub enum Follow {
    Pinned,
    Live,
}
#[derive(Serialize, Deserialize)]
pub enum Trigger {
    Event { confirmation: Option<String> },
    Reminder,
    Weekly { approved: Skill, follow: Follow },
}
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub enum Status {
    Waiting,
    NeedsApproval,
    Paused,
    Revoked,
    Delivered,
}
#[derive(Serialize, Deserialize)]
pub struct Commitment {
    pub goal: String,
    /// For a weekly plan this is the skill name.
    pub source: String,
    pub created_at: i64,
    pub revision: u64,
    pub trigger: Trigger,
    pub status: Status,
    pub due_at: i64,
    pub next_check: Option<i64>,
    pub revoked_at: Option<i64>,
    pub evidence: Option<String>,
    /// Earlier due dates paired with the time of the owner's edit.
    pub rescheduled: Vec<(i64, i64)>,
}
/// The receipt proves a local inbox write only.
#[derive(Debug, Serialize, Deserialize)]
pub struct Receipt {
    pub id: String,
    pub commitment: String,
    pub revision: u64,
    pub skill_version: Option<u64>,
    pub message: String,
    pub due_at: i64,
    pub at: i64,
}
impl Commitment {
    fn skill<'a>(&'a self, skills: &'a BTreeMap<String, Skill>) -> Option<&'a Skill> {
        let Trigger::Weekly { approved, follow } = &self.trigger else {
            return None;
        };
        match follow {
            Follow::Pinned => Some(approved),
            Follow::Live => skills
                .get(&self.source)
                .filter(|s| s.requires.is_subset(&approved.requires)),
        }
    }
    fn cadence(&self) -> Option<Cadence> {
        if self.status != Status::Waiting || self.revoked_at.is_some() {
            return None;
        }
        match self.trigger {
            Trigger::Event { confirmation: None } => None,
            Trigger::Weekly { .. } => Some(Cadence::Weekly),
            _ => Some(Cadence::Once),
        }
    }
    pub(super) fn refresh(
        &mut self,
        policy: &Policy,
        skills: &BTreeMap<String, Skill>,
        now: i64,
    ) -> io::Result<()> {
        self.next_check = None;
        if !matches!(self.status, Status::Waiting | Status::NeedsApproval) {
            return Ok(());
        }
        if matches!(self.trigger, Trigger::Weekly { .. }) && self.skill(skills).is_none() {
            self.status = Status::NeedsApproval;
            return Ok(());
        }
        self.status = Status::Waiting;
        self.next_check = Some(match self.trigger {
            Trigger::Event { confirmation: None } => self.due_at,
            _ => policy.next_wake(self.due_at, now)?,
        });
        Ok(())
    }
}
impl Overview {
    /// Time passing can advance an overdue wake even on a preference edit.
    /// At the same timestamp a targeted edit needs only a map lookup.
    pub(super) fn refresh(&mut self, scope: Refresh<'_>, advanced: bool) -> io::Result<()> {
        if !advanced {
            match scope {
                Refresh::None => return Ok(()),
                Refresh::Item(id) => {
                    return self
                        .commitments
                        .get_mut(id)
                        .ok_or_else(|| invalid("unknown commitment"))?
                        .refresh(&self.policy, &self.skills, self.now);
                }
                _ => {}
            }
        }
        for (id, item) in &mut self.commitments {
            let changed = match scope {
                Refresh::All => true,
                Refresh::Item(key) => id == key,
                Refresh::LiveSkill(name) => {
                    item.source == name
                        && matches!(
                            item.trigger,
                            Trigger::Weekly {
                                follow: Follow::Live,
                                ..
                            }
                        )
                }
                Refresh::None => false,
            };
            if changed || (advanced && item.next_check.is_some_and(|at| at < self.now)) {
                item.refresh(&self.policy, &self.skills, self.now)?;
            }
        }
        Ok(())
    }
    fn create(
        &mut self,
        id: &str,
        goal: &str,
        source: &str,
        due_at: i64,
        trigger: Trigger,
    ) -> io::Result<()> {
        if self.commitments.contains_key(id) || due_at < self.now {
            return Err(invalid("duplicate commitment or past due date"));
        }
        self.commitments.insert(
            required(id)?,
            Commitment {
                goal: required(goal)?,
                source: required(source)?,
                created_at: self.now,
                revision: 1,
                trigger,
                status: Status::Waiting,
                due_at,
                next_check: None,
                revoked_at: None,
                evidence: None,
                rescheduled: Vec::new(),
            },
        );
        Ok(())
    }
    fn item(&mut self, id: &str) -> io::Result<&mut Commitment> {
        self.commitments
            .get_mut(id)
            .ok_or_else(|| invalid("unknown commitment"))
    }
    /// Posting and consuming the trigger share one storage transaction.
    fn post(&mut self, only: Option<&str>) -> io::Result<()> {
        let bound = only.map_or(std::ops::Bound::Unbounded, std::ops::Bound::Included);
        let jobs = self
            .commitments
            .range_mut::<str, _>((bound, bound))
            .filter_map(|(id, item)| {
                let cadence = item.cadence()?;
                let due = item.due_at;
                Some(((id, item), due, cadence))
            });
        for wake in self.policy.due(self.now, jobs)? {
            let (id, item) = wake.key;
            let (message, skill_version) = match &item.trigger {
                Trigger::Event {
                    confirmation: Some(text),
                } => (text.clone(), None),
                Trigger::Event { confirmation: None } => return Err(denied()),
                Trigger::Reminder => (item.goal.clone(), None),
                Trigger::Weekly { .. } => {
                    let skill = item.skill(&self.skills).ok_or_else(denied)?;
                    (skill.message.clone(), Some(skill.version))
                }
            };
            self.inbox.push(Receipt {
                id: format!("notice-{}", self.inbox.len() + 1),
                commitment: id.clone(),
                revision: item.revision,
                skill_version,
                message,
                due_at: item.due_at,
                at: self.now,
            });
            match wake.next_due {
                Some(next) => item.due_at = next,
                None => item.status = Status::Delivered,
            }
        }
        Ok(())
    }
}
impl Personal {
    /// Earliest local inbox wake. Unconfirmed external events wait for evidence.
    pub fn next_wake(&self) -> io::Result<Option<i64>> {
        Ok(self
            .view()?
            .commitments
            .values()
            .filter(|item| item.cadence().is_some())
            .filter_map(|item| item.next_check)
            .min())
    }
    pub fn policy(&self, policy: Policy, now: i64) -> io::Result<()> {
        policy.validate()?;
        self.change(now, Refresh::All, |state| {
            for item in state.commitments.values_mut() {
                if matches!(item.trigger, Trigger::Weekly { .. }) && item.revoked_at.is_none() {
                    item.due_at = state.policy.rebase(item.due_at, &policy)?;
                }
            }
            state.policy = policy;
            Ok(())
        })
    }
    /// A clock wake alone never proves an external event.
    pub fn track(
        &self,
        id: &str,
        goal: &str,
        source: &str,
        next_check: i64,
        now: i64,
    ) -> io::Result<()> {
        self.change(now, Refresh::Item(id), |s| {
            s.create(
                id,
                goal,
                source,
                next_check,
                Trigger::Event { confirmation: None },
            )
        })
    }
    pub fn remind(
        &self,
        id: &str,
        goal: &str,
        source: &str,
        due_at: i64,
        now: i64,
    ) -> io::Result<()> {
        self.change(now, Refresh::Item(id), |s| {
            s.create(id, goal, source, due_at, Trigger::Reminder)
        })
    }
    /// Call only after the host verified this evidence against the goal revision.
    /// Duplicate delivery of that event can flush a deferred receipt, never add a second.
    pub fn confirm(
        &self,
        id: &str,
        revision: u64,
        evidence: &str,
        message: &str,
        now: i64,
    ) -> io::Result<()> {
        self.change(now, Refresh::Item(id), |state| {
            let item = state.item(id)?;
            let Trigger::Event { confirmation } = &mut item.trigger else {
                return Err(invalid("not an event"));
            };
            if item.revoked_at.is_some() || item.revision != revision {
                return Err(denied());
            }
            if let Some(previous) = confirmation {
                if previous != message || item.evidence.as_deref() != Some(evidence) {
                    return Err(invalid("conflicting confirmation"));
                }
            } else {
                item.evidence = Some(required(evidence)?);
                *confirmation = Some(required(message)?);
                item.due_at = now;
            }
            state.post(Some(id))
        })
    }
    pub fn publish(&self, name: &str, skill: Skill, now: i64) -> io::Result<()> {
        self.change(now, Refresh::LiveSkill(name), |state| {
            if skill.version == 0
                || skill.message.trim().is_empty()
                || skill.requires.iter().any(|scope| scope.trim().is_empty())
                || state
                    .skills
                    .get(name)
                    .is_some_and(|old| old.version >= skill.version)
            {
                return Err(invalid("invalid or stale skill"));
            }
            state.skills.insert(required(name)?, skill);
            Ok(())
        })
    }
    /// The owner's approval binds the displayed version, including its scope.
    pub fn weekly(
        &self,
        id: &str,
        name: &str,
        version: u64,
        follow: Follow,
        first_due: i64,
        now: i64,
    ) -> io::Result<()> {
        self.change(now, Refresh::Item(id), |state| {
            let approved = state
                .skills
                .get(name)
                .filter(|s| s.version == version)
                .ok_or_else(denied)?
                .clone();
            state.create(
                id,
                &format!("Weekly {name}"),
                name,
                first_due,
                Trigger::Weekly { approved, follow },
            )
        })
    }
    pub fn pause(&self, id: &str, now: i64) -> io::Result<()> {
        self.change(now, Refresh::Item(id), |state| {
            let item = state.item(id)?;
            if !matches!(item.trigger, Trigger::Weekly { .. }) || item.revoked_at.is_some() {
                return Err(invalid("not an active weekly plan"));
            }
            if item.status != Status::Paused {
                item.status = Status::Paused;
                item.revision += 1;
            }
            Ok(())
        })
    }
    /// Replanning a paused weekly responsibility explicitly resumes it.
    pub fn reschedule(&self, id: &str, revision: u64, due_at: i64, now: i64) -> io::Result<()> {
        self.change(now, Refresh::Item(id), |state| {
            let item = state.item(id)?;
            if item.revision != revision
                || due_at < now
                || item.evidence.is_some()
                || matches!(item.status, Status::Delivered | Status::Revoked)
            {
                return Err(invalid("stale or closed commitment"));
            }
            item.rescheduled.push((item.due_at, now));
            item.due_at = due_at;
            item.revision += 1;
            item.status = Status::Waiting;
            Ok(())
        })
    }
    pub fn revoke(&self, id: &str, now: i64) -> io::Result<()> {
        self.change(now, Refresh::Item(id), |state| {
            let item = state.item(id)?;
            item.revoked_at.get_or_insert(now);
            item.status = Status::Revoked;
            if let Trigger::Event { confirmation } = &mut item.trigger {
                *confirmation = None;
                item.evidence = None;
            }
            Ok(())
        })
    }
    pub fn tick(&self, now: i64) -> io::Result<()> {
        self.change(now, Refresh::All, |state| state.post(None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targeted_refresh_matches_full_schedule_at_scale() -> io::Result<()> {
        let mut state = Overview::default();
        for n in 0..5000 {
            state.create(&n.to_string(), "task", "owner", n, Trigger::Reminder)?;
        }
        state.refresh(Refresh::All, false)?;
        for now in [0, 1, 1001, 3000] {
            let advanced = state.now != now;
            state.now = now;
            state.item("4999")?.due_at = now + 10;
            state.refresh(Refresh::Item("4999"), advanced)?;
            let checks: Vec<_> = state
                .commitments
                .values()
                .map(|item| item.next_check)
                .collect();
            state.refresh(Refresh::All, false)?;
            assert!(
                state
                    .commitments
                    .values()
                    .map(|item| item.next_check)
                    .eq(checks)
            );
        }
        let elapsed = |state: &mut Overview, scope: fn() -> Refresh<'static>| -> io::Result<u128> {
            let started = std::time::Instant::now();
            for _ in 0..100 {
                std::hint::black_box(&mut *state).refresh(scope(), false)?;
            }
            Ok(started.elapsed().as_micros())
        };
        let full = elapsed(&mut state, || Refresh::All)?;
        let one = elapsed(&mut state, || Refresh::Item("4999"))?;
        println!("personal items=5000 refreshes=100 full_us={full} one_us={one}");
        Ok(())
    }
}
