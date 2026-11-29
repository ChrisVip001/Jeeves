use super::resume_turn;
use crate::{EventSink, Server};

/// Resume every `open` checkpoint. Called once per transport start; each resume runs as its
/// own task, so one broken turn never blocks the others (or the request loop).
pub async fn reconcile(server: &Server, sink: &EventSink) {
    if let Err(error) = server.engine.usage.charge_pending(None, None).await {
        eprintln!("(jeeves) cannot recover reported model usage; recovery stopped: {error}");
        return;
    }
    let work = match server.engine.checkpoints.recovery_plan().await {
        Ok(rows) => rows,
        Err(e) => {
            eprintln!(
                "(jeeves) checkpoint reconciliation could not read the database (nothing resumes, startup is not blocked): {e}"
            );
            return;
        }
    };
    #[cfg(feature = "assistant")]
    for task in work.documents {
        crate::task::document::kick(server, sink, &task);
    }
    #[cfg(not(feature = "assistant"))]
    let _ = work.documents;
    let max_age = server.settings().resume_max_age_minutes;
    let now = chrono::Utc::now().naive_utc();
    let clocks =
        jeeves_state::schedule_completions::ScheduleCompletions::new(server.engine.pool.clone());
    for row in work.turns {
        if let Err(reason) =
            jeeves_harness::measurement::restore_observation(&server.engine.pool, &row).await
        {
            crate::task::contract::stop_recovery(server, sink, &row, &reason).await;
            continue;
        }
        match clocks
            .owns_checkpoint(&row.turn_id, &row.session_id, &row.user_message)
            .await
        {
            Ok(true) => {
                crate::task::contract::stop_recovery(server, sink, &row,
                    "Interrupted clock occurrence. Reconcile the schedule before starting another model turn.").await;
                continue;
            }
            Err(error) => {
                eprintln!("(jeeves) cannot verify clock checkpoint ownership: {error}");
                continue;
            }
            Ok(false) => {}
        }
        if row.run_id.is_some() && row.round_id.is_some() {
            let charged = match crate::task::contract::checkpoint_usage(&row.usage_json) {
                Ok(usage) => crate::task::contract::charge_checkpoint(server, &row, usage).await,
                Err(error) => Err(error),
            };
            if let Err(error) = charged {
                crate::task::contract::stop_recovery(
                    server,
                    sink,
                    &row,
                    &format!("Checkpoint usage could not be charged: {error}"),
                )
                .await;
                continue;
            }
        }
        if let Some(age) = age_minutes(&row.updated_at, now)
            && max_age > 0
            && age > i64::from(max_age)
        {
            match jeeves_runtime::restore::expire_stale(&server.engine.pool, &row).await {
                Ok(false) => {}
                Ok(true) => {
                    eprintln!(
                        "(jeeves) skipped automatic recovery of {} at age {} (limit {})",
                        row.turn_id,
                        humanize(age),
                        humanize(i64::from(max_age))
                    );
                    continue;
                }
                Err(error) => {
                    crate::task::contract::stop_recovery(server, sink, &row, &error.to_string())
                        .await;
                    continue;
                }
            }
        }
        eprintln!(
            "(jeeves) reconcile: found unfinished turn {} ({} rounds done), resuming automatically",
            row.turn_id, row.iterations
        );
        let server = server.clone();
        let sink = sink.clone();
        tokio::spawn(async move { resume_turn(&server, &sink, row, None).await });
    }
}

/// How long ago the checkpoint was written, in minutes — `None` when the stamp is unreadable.
///
/// `updated_at` comes from SQLite's `datetime('now')`: UTC, second resolution, no zone
/// marker. A stamp we cannot parse is **not** treated as stale: refusing to resume costs
/// the human work they asked for, while resuming is exactly what the old rule did. Unknown
/// is a reason to be loud on stderr, not a reason to throw a turn away.
pub(crate) fn age_minutes(updated_at: &str, now: chrono::NaiveDateTime) -> Option<i64> {
    let at = chrono::NaiveDateTime::parse_from_str(updated_at.trim(), "%Y-%m-%d %H:%M:%S").ok()?;
    Some((now - at).num_minutes())
}

/// 90 → `1 hour`, 3000 → `2 days`. Rounded down on purpose: "2 days ago" must not read as 1.
pub(crate) fn humanize(minutes: i64) -> String {
    if minutes >= 1_440 {
        format!("{} days", minutes / 1_440)
    } else if minutes >= 60 {
        format!("{} hours", minutes / 60)
    } else {
        format!("{} minutes", minutes.max(0))
    }
}
