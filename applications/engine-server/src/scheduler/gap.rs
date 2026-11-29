//! A clock that jumped forward (the machine slept, or the process was frozen) is not the same as a
//! process that was down. The resident loop notices the jump and runs one reconcile pass over the
//! gap, with the same rules as startup catch-up: a trigger that was never claimed and is inside
//! `catch_up` fires once (the latest one, not a chain); a claimed one is never replayed; a job with
//! `catch_up` off is reported as missed and left alone. One-shot jobs are skipped: `once` sees
//! their overdue minute on the next tick. Nothing here is silent.

use chrono::{NaiveDateTime, TimeDelta, Timelike};

use super::{Job, Server, last_missed};

/// Same cap as startup catch-up: older misses are not worth a scan.
const LOOKBACK_DAYS: i64 = 7;

fn minute_start(at: NaiveDateTime) -> NaiveDateTime {
    at.date()
        .and_hms_opt(at.hour(), at.minute(), 0)
        .expect("existing hour and minute")
}

/// A missed cron slot exists only when an entire calendar minute went unobserved.
pub fn is_gap(last_tick: NaiveDateTime, now: NaiveDateTime) -> bool {
    (minute_start(now) - minute_start(last_tick)).num_minutes() > 1
}

/// What a job missed inside the gap: the latest trigger strictly after `after` (the last confirmed
/// fire, or the last tick) and strictly before the current minute, which the normal path owns.
pub fn missed_in_gap(job: &Job, after: NaiveDateTime, now: NaiveDateTime) -> Option<NaiveDateTime> {
    let minute = TimeDelta::try_minutes(1).expect("one minute is valid");
    let now = minute_start(now);
    let from =
        (minute_start(after) + minute).max(now - TimeDelta::try_days(LOOKBACK_DAYS).expect("days"));
    let to = now - minute;
    if from > to {
        return None;
    }
    last_missed(job, from, to)
}

/// Audit each matching minute in the bounded catch-up window except the selected slot.
pub(super) async fn record_skips(
    server: &Server,
    job: &Job,
    after: NaiveDateTime,
    through: NaiveDateTime,
    selected: Option<NaiveDateTime>,
    reason: &str,
) -> anyhow::Result<()> {
    let end = minute_start(through);
    let mut at =
        (minute_start(after) + TimeDelta::minutes(1)).max(end - TimeDelta::days(LOOKBACK_DAYS));
    let mut minutes = Vec::new();
    while at <= end {
        if selected.map(minute_start) != Some(at) && super::cron_matches(&job.cron, at) {
            minutes.push(at.format("%Y-%m-%dT%H:%M").to_string());
        }
        at += TimeDelta::minutes(1);
    }
    if !minutes.is_empty() {
        sqlx::query(
            "INSERT OR IGNORE INTO schedule_skips(name,minute,reason)
            SELECT ?1,value,?2 FROM json_each(?3) WHERE NOT EXISTS(
            SELECT 1 FROM wake_inbox WHERE source_key='schedule:'||?1||':'||value)",
        )
        .bind(&job.name)
        .bind(reason)
        .bind(serde_json::to_string(&minutes)?)
        .execute(&server.engine.pool)
        .await?;
    }
    Ok(())
}

/// What to do with one job's miss.
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Nothing,
    Fire(NaiveDateTime),
    /// `catch_up` is off: say so, do not run.
    Report(NaiveDateTime),
    /// A claimed trigger is unsettled: never replayed, a human decides.
    Blocked,
}

pub fn verdict(job: &Job, missed: Option<NaiveDateTime>, claim_pending: bool) -> Verdict {
    match (missed, claim_pending) {
        (None, _) => Verdict::Nothing,
        (Some(_), true) => Verdict::Blocked,
        (Some(at), false) if job.catch_up => Verdict::Fire(at),
        (Some(at), false) => Verdict::Report(at),
    }
}

/// The reconcile pass over a gap. Every outcome is a stderr line; a fired catch-up carries a note
/// in its prompt saying why it ran late.
pub(super) async fn reconcile(
    server: &crate::Server,
    jobs: &[Job],
    last_tick: NaiveDateTime,
    now: NaiveDateTime,
    fired: &mut std::collections::HashMap<String, String>,
) {
    let schedules = jeeves_state::Schedules::new(server.state_pool());
    eprintln!(
        "(jeeves) the clock jumped from {} to {} (the machine slept?); checking for missed triggers",
        last_tick.format("%Y-%m-%d %H:%M"),
        now.format("%Y-%m-%d %H:%M")
    );
    for job in jobs.iter().filter(|job| job.run_at.is_none()) {
        let after = match schedules.last_fired(&job.name).await {
            Ok(Some(text)) => NaiveDateTime::parse_from_str(&text, "%Y-%m-%dT%H:%M")
                .ok()
                .map_or(last_tick, |fired_at| fired_at.max(last_tick)),
            _ => last_tick,
        };
        let missed = missed_in_gap(job, after, now);
        let pending = matches!(schedules.pending_claim(&job.name).await, Ok(Some(_)));
        let current_due = super::cron_matches(&job.cron, now);
        let reason = if pending {
            "Previous occurrence still owns this schedule"
        } else if job.catch_up {
            "Superseded by the latest catch-up minute"
        } else {
            "Catch-up disabled"
        };
        let selected = missed.filter(|_| !pending && job.catch_up && !current_due);
        if let Err(error) = record_skips(
            server,
            job,
            after,
            minute_start(now) - TimeDelta::minutes(1),
            selected,
            reason,
        )
        .await
        {
            eprintln!("(jeeves) could not record skipped triggers: {error}");
        }
        if job.catch_up && current_due {
            continue;
        }
        match verdict(job, missed, pending) {
            Verdict::Nothing => {}
            Verdict::Blocked | Verdict::Report(_) => {
                eprintln!("(jeeves) schedule '{}': {reason}", job.name);
            }
            Verdict::Fire(at) => {
                eprintln!(
                    "(jeeves) job '{}' missed its {} trigger while the clock jumped; running it once now",
                    job.name,
                    at.format("%Y-%m-%d %H:%M")
                );
                let late = Job {
                    prompt: format!(
                        "{}\n\n(catch-up: the scheduler missed the {} trigger.)",
                        job.prompt,
                        at.format("%Y-%m-%d %H:%M")
                    ),
                    ..job.clone()
                };
                if let Err(error) = super::fire::fire(server, &late, at).await {
                    eprintln!(
                        "(jeeves) the catch-up run of job '{}' failed: {error}",
                        job.name
                    );
                }
                fired.insert(job.name.clone(), now.format("%Y-%m-%dT%H:%M").to_string());
            }
        }
    }
}
