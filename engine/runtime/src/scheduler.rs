//! Deterministic scheduling in UTC minutes. The host advances time or delivers
//! an event. Consume due occurrences and record their effects in the same
//! Store transaction so competing clients always use the latest schedule.
use serde::{Deserialize, Serialize};
use std::io::{self, Error, ErrorKind};

const DAY: i64 = 1440;
const WEEK: i64 = DAY * 7;

fn shift(time: i64, minutes: i64) -> io::Result<i64> {
    time.checked_add(minutes)
        .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "time overflow"))
}

/// Persist this watermark alongside the schedules it governs.
pub fn advance(clock: &mut i64, now: i64) -> io::Result<()> {
    if now < *clock {
        return Err(Error::new(ErrorKind::InvalidInput, "clock moved backwards"));
    }
    *clock = now;
    Ok(())
}

#[derive(Default, Serialize, Deserialize)]
pub struct Policy {
    /// Fixed offset in minutes. The host supplies changes, including DST.
    pub utc_offset: i16,
    /// Local minutes from midnight, inclusive start and exclusive end.
    pub quiet: Option<(u16, u16)>,
    pub vacation_until: Option<i64>,
}

#[derive(Clone, Copy)]
pub enum Cadence {
    Once,
    Weekly,
}

pub struct Occurrence<K> {
    pub key: K,
    /// The next nominal time, or None for a consumed one-shot.
    pub next_due: Option<i64>,
}

impl Policy {
    pub fn validate(&self) -> io::Result<()> {
        if !(-840..=840).contains(&self.utc_offset)
            || self
                .quiet
                .is_some_and(|(a, b)| a >= 1440 || b >= 1440 || a == b)
        {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "invalid local time policy",
            ));
        }
        Ok(())
    }

    /// Keep wall time stable across an explicit change of offset.
    pub fn rebase(&self, due_at: i64, new: &Self) -> io::Result<i64> {
        shift(
            due_at,
            i64::from(self.utc_offset) - i64::from(new.utc_offset),
        )
    }

    /// Recheck the current quiet window even if the nominal wake was missed.
    pub fn next_wake(&self, due_at: i64, now: i64) -> io::Result<i64> {
        self.validate()?;
        let time = due_at.max(now).max(self.vacation_until.unwrap_or(now));
        if let Some((start, end)) = self.quiet {
            let local = (time.rem_euclid(DAY) + i64::from(self.utc_offset)).rem_euclid(DAY);
            let elapsed = (local - i64::from(start)).rem_euclid(DAY);
            let duration = (i64::from(end) - i64::from(start)).rem_euclid(DAY);
            if elapsed < duration {
                return shift(time, duration - elapsed);
            }
        }
        Ok(time)
    }

    /// Only pass enabled jobs. Missed weeks merge into one occurrence without
    /// shifting future wakes by the delay. Input order breaks ties.
    pub fn due<K>(
        &self,
        now: i64,
        jobs: impl IntoIterator<Item = (K, i64, Cadence)>,
    ) -> io::Result<Vec<Occurrence<K>>> {
        let mut due = Vec::new();
        for (key, time, cadence) in jobs {
            if self.next_wake(time, now)? > now {
                continue;
            }
            let next_due = match cadence {
                Cadence::Once => None,
                Cadence::Weekly => {
                    let late = (now.rem_euclid(WEEK) - time.rem_euclid(WEEK)).rem_euclid(WEEK);
                    Some(shift(now, WEEK - late)?)
                }
            };
            due.push(Occurrence { key, next_due });
        }
        Ok(due)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weekly_missed_occurrences_merge_without_shifting_the_schedule() {
        let policy = Policy::default();
        let due_at = 10 * DAY + 9 * 60;
        let now = due_at + 2 * WEEK + 3 * DAY + 17;
        let due = policy
            .due(now, [("weekly", due_at, Cadence::Weekly)])
            .unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].next_due, Some(due_at + 3 * WEEK));
        assert!(
            policy.due(now, [("once", due_at, Cadence::Once)]).unwrap()[0]
                .next_due
                .is_none()
        );
        assert!(
            policy
                .due(due_at - 1, [("future", due_at, Cadence::Once)])
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn quiet_hours_wrap_midnight_and_survive_clock_offset_changes() {
        let policy = Policy {
            utc_offset: 0,
            quiet: Some((22 * 60, 7 * 60)),
            vacation_until: None,
        };
        policy.validate().unwrap();
        assert_eq!(policy.next_wake(23 * 60, 23 * 60).unwrap(), 31 * 60);
        assert_eq!(policy.next_wake(6 * 60 + 59, 6 * 60 + 59).unwrap(), 7 * 60);
        assert_eq!(policy.next_wake(7 * 60, 7 * 60).unwrap(), 7 * 60);
        let shifted = Policy {
            utc_offset: 60,
            ..policy
        };
        assert_eq!(policy.rebase(22 * 60, &shifted).unwrap(), 21 * 60);
        assert_eq!(shifted.next_wake(22 * 60, 22 * 60).unwrap(), 30 * 60);
        assert!(
            Policy {
                quiet: Some((100, 100)),
                ..Policy::default()
            }
            .next_wake(0, 0)
            .is_err()
        );
    }

    #[test]
    fn clock_watermark_never_moves_backwards() {
        let mut clock = 100;
        advance(&mut clock, 100).unwrap();
        assert_eq!(clock, 100);
        assert!(advance(&mut clock, 99).is_err());
        assert_eq!(clock, 100);
        advance(&mut clock, 140).unwrap();
        assert_eq!(clock, 140);
    }
}
