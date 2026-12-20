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
