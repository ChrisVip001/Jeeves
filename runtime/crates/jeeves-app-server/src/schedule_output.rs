//! Deliver a frozen scheduled result through the Engine using the standing local outbox grant.
use anyhow::{Result, ensure};
use jeeves_engine::workflow::{Assignment, Driver, Journal, Phase, Run, Strategy};
use jeeves_engine_local::{FileInbox, React, copy_document};
use jeeves_state::schedule_completions::{ScheduleCompletions, ScheduleOutputRow};
use std::path::Path;

const OUTBOX: &str = "schedule-outbox";

struct Checkpoint<'a> {
    rows: &'a ScheduleCompletions,
    row: &'a ScheduleOutputRow,
}

impl Journal for Checkpoint<'_> {
    async fn save(&self, run: &Run, previous: i64) -> Result<()> {
        self.rows
            .save_output(
                &self.row.name,
                &self.row.minute,
                previous,
                &serde_json::to_string(run)?,
                matches!(run.phase, Phase::Delivered(_)),
            )
            .await
    }
}

async fn materialize(
    rows: &ScheduleCompletions,
    home: &Path,
    row: &ScheduleOutputRow,
) -> Result<()> {
    let dir = home.join("outbox");
    let inbox = FileInbox::new(&dir, OUTBOX, &row.output_path, &row.output)?;
    let id = format!("schedule:{}:{}", row.name, row.minute);
    let assignment = Assignment {
        id: id.clone(),
        strategy: Strategy::Copy,
        source: inbox.content_digest.clone(),
        inbox: OUTBOX.into(),
        destination: row.output_path.clone(),
    };
    let mut run = match &row.output_checkpoint {
        Some(json) => {
            let run: Run = serde_json::from_str(json)?;
            ensure!(
                run.assignment == assignment
                    && run.execution_id == id
                    && run.revision == row.output_revision,
                "Scheduled file checkpoint identity differs from the committed output"
            );
            run
        }
        None => {
            ensure!(row.output_revision == 0, "Missing file delivery checkpoint");
            Run::new(id, assignment)?
        }
    };
    let journal = Checkpoint { rows, row };
    let clock = || Ok(chrono::Utc::now().timestamp() as u64);
    loop {
        run.drive(
            &journal,
            &inbox,
            Some(Driver::<React>::Deterministic(copy_document)),
            clock,
        )
        .await?;
        match run.phase {
            Phase::Delivered(_) => return Ok(()),
            Phase::AwaitingApproval => {
                let op = run.prepared()?;
                inbox.preflight(op)?;
                run.review(
                    &journal,
                    run.revision,
                    &op.digest(),
                    true,
                    clock()?,
                    u64::MAX,
                )
                .await?;
            }
            _ => anyhow::bail!("File delivery requires review"),
        }
    }
}

pub(crate) async fn deliver(rows: &ScheduleCompletions, home: &Path) {
    let pending = match rows.pending_outputs().await {
        Ok(rows) => rows,
        Err(error) => {
            eprintln!("(jeeves) schedule output outbox unavailable: {error}");
            return;
        }
    };
    for row in pending {
        if let Err(error) = materialize(rows, home, &row).await {
            eprintln!(
                "(jeeves) schedule '{}' file delivery remains pending: {error:#}",
                row.name
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jeeves_state::schedule_completions::ScheduleCompletion;

    #[tokio::test]
    async fn output_retry_uses_the_committed_result_without_overwriting_human_changes() {
        let home = tempfile::tempdir().unwrap();
        let pool = jeeves_state::open(&home.path().join("state.db"))
            .await
            .unwrap();
        let schedules = jeeves_state::Schedules::new(pool.clone());
        let rows = ScheduleCompletions::new(pool);
        schedules.ensure("job", true, "outbox").await.unwrap();
        schedules.claim("job", "minute").await.unwrap();
        rows.settle(ScheduleCompletion {
            name: "job",
            minute: "minute",
            status: "produced",
            detail: "",
            output: "original report",
            preview: "report",
            output_path: Some("report.md"),
            notify_requested: false,
            notify_target: None,
        })
        .await
        .unwrap();
        std::fs::write(home.path().join("outbox"), "unavailable directory").unwrap();
        deliver(&rows, home.path()).await;
        assert!(!rows.output_delivered("job", "minute").await.unwrap());
        std::fs::remove_file(home.path().join("outbox")).unwrap();
        std::fs::create_dir(home.path().join("outbox")).unwrap();
        let path = home.path().join("outbox/report.md");
        std::fs::write(&path, "human changes").unwrap();
        deliver(&rows, home.path()).await;
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "human changes");
        assert!(!rows.output_delivered("job", "minute").await.unwrap());
        std::fs::remove_file(&path).unwrap();
        deliver(&rows, home.path()).await;
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "original report");
        assert!(rows.output_delivered("job", "minute").await.unwrap());
        assert!(!schedules.claim_once("job", "minute").await.unwrap());
    }

    #[tokio::test]
    async fn committed_text_has_no_delivery_receipt_until_the_receiver_accepts() {
        let home = tempfile::tempdir().unwrap();
        let pool = jeeves_state::open(&home.path().join("state.db"))
            .await
            .unwrap();
        let rows = ScheduleCompletions::new(pool.clone());
        jeeves_state::Schedules::new(pool.clone())
            .ensure("large", true, "outbox")
            .await
            .unwrap();
        rows.admit("large", "minute", "prepare a report", None)
            .await
            .unwrap();
        let body = "界".repeat(80_000);
        rows.settle(ScheduleCompletion {
            name: "large",
            minute: "minute",
            status: "produced",
            detail: "",
            output: &body,
            preview: "large report",
            output_path: Some("large.md"),
            notify_requested: true,
            notify_target: Some("test"),
        })
        .await
        .unwrap();
        let state =
            || sqlx::query_scalar::<_, String>("SELECT state FROM wake_inbox").fetch_one(&pool);
        assert_eq!(state().await.unwrap(), "pending");
        sqlx::query("CREATE TRIGGER lose_ack BEFORE UPDATE OF output_written_at ON schedule_completions WHEN NEW.output_written_at IS NOT NULL BEGIN SELECT RAISE(ABORT,'lost receipt'); END")
            .execute(&pool).await.unwrap();
        deliver(&rows, home.path()).await;
        let file = home.path().join("outbox/large.md");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), body);
        let modified = file.metadata().unwrap().modified().unwrap();
        assert_eq!(state().await.unwrap(), "pending");
        assert!(rows.pending().await.unwrap().is_empty());
        sqlx::query("DROP TRIGGER lose_ack")
            .execute(&pool)
            .await
            .unwrap();
        let reopened = ScheduleCompletions::new(pool.clone());
        assert_eq!(reopened.reconcile_unfinished_turns().await.unwrap(), 0);
        let moved = home.path().join("collected.md");
        std::fs::rename(&file, &moved).unwrap();
        deliver(&reopened, home.path()).await;
        assert!(
            !file.exists(),
            "An output collected before its receipt must not be issued again"
        );
        assert_eq!(state().await.unwrap(), "pending");
        std::fs::rename(moved, &file).unwrap();
        deliver(&reopened, home.path()).await;
        deliver(&reopened, home.path()).await;
        assert_eq!(state().await.unwrap(), "delivered");
        assert_eq!(file.metadata().unwrap().modified().unwrap(), modified);
        assert_eq!(rows.pending().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn output_paths_cannot_escape_the_outbox() {
        use jeeves_engine::workflow::{Inbox, Operation};
        let home = tempfile::tempdir().unwrap();
        assert!(FileInbox::new(home.path(), OUTBOX, "../escape.md", "blocked").is_err());
        let inbox = FileInbox::new(home.path(), OUTBOX, "report.md", "original").unwrap();
        let op = Operation {
            id: "test".into(),
            inbox: OUTBOX.into(),
            destination: "report.md".into(),
            body: inbox.content_digest.clone(),
        };
        inbox.publish(&op).await.unwrap();
        inbox.publish(&op).await.unwrap();
        let replacement = FileInbox::new(home.path(), OUTBOX, "report.md", "replacement").unwrap();
        assert!(replacement.publish(&op).await.is_err());
        assert!(
            replacement
                .publish(&Operation {
                    body: replacement.content_digest.clone(),
                    ..op
                })
                .await
                .is_err()
        );
        assert_eq!(
            std::fs::read(home.path().join("report.md")).unwrap(),
            b"original"
        );
    }
}
