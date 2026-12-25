use super::{Account, Overview, Policy, Refresh, denied, invalid, required};
use jeeves_runtime::scheduler::Cadence;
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
#[derive(Clone, Copy, Default, Serialize, Deserialize)]
pub enum Follow {
    #[default]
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
/// The receipt proves a local outbox write only.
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
    pub(super) fn replan(&mut self, revision: u64, due_at: i64, now: i64) -> io::Result<()> {
        if self.revision != revision
            || due_at < now
            || self.evidence.is_some()
            || matches!(self.status, Status::Delivered | Status::Revoked)
        {
            return Err(invalid("stale or closed commitment"));
        }
        self.rescheduled.push((self.due_at, now));
        self.due_at = due_at;
        self.revision += 1;
        self.status = Status::Waiting;
        Ok(())
    }
    pub(super) fn skill<'a>(&'a self, skills: &'a BTreeMap<String, Skill>) -> Option<&'a Skill> {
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
    pub(super) fn cadence(&self) -> Option<Cadence> {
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
    pub(super) fn create(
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
    pub(super) fn skill_version(&self, name: &str, version: u64) -> io::Result<&Skill> {
        self.skills
            .get(name)
            .filter(|s| s.version == version)
            .ok_or_else(denied)
    }
}
impl Account {
    /// An edit from a different client must not silently overwrite a vacation
    /// or shift a newly replanned weekly occurrence.
    pub fn set_policy(&self, expected_revision: u64, policy: Policy, now: i64) -> io::Result<()> {
        policy.validate()?;
        self.change(now, Refresh::All, |state| {
            if state.policy_revision != expected_revision {
                return Err(invalid("Schedule settings changed. Refresh and try again."));
            }
            for item in state.commitments.values_mut() {
                if matches!(item.trigger, Trigger::Weekly { .. }) && item.revoked_at.is_none() {
                    let due = state.policy.rebase(item.due_at, &policy)?;
                    if due != item.due_at {
                        item.due_at = due;
                        item.revision += 1;
                    }
                }
            }
            state.policy = policy;
            state.policy_revision += 1;
            Ok(())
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
            state.commitments.get_mut("4999").unwrap().due_at = now + 10;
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
        println!("commitment items=5000 refreshes=100 full_us={full} one_us={one}");
        Ok(())
    }
}
