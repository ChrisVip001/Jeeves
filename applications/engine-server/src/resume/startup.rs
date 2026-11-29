use super::resume_turn;
use crate::{EventSink, Server};
use jeeves_runtime::resume_timing::{age_minutes, humanize};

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
