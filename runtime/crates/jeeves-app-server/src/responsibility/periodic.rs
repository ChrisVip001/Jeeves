//! The activated recurring plan authorizes one exact private reminder per occurrence.
use crate::Server;
use anyhow::{Context, Result, ensure};
use jeeves_engine::workflow::{Assignment, Driver, Journal, Phase, Run, Strategy};
use jeeves_engine_local::{LocalInbox, React, copy_document};
use jeeves_state::responsibility_runs;
use sqlx::SqlitePool;

struct Checkpoint<'a> {
    pool: &'a SqlitePool,
    key: &'a str,
}

impl Journal for Checkpoint<'_> {
    async fn save(&self, run: &Run, previous: i64) -> Result<()> {
        let requires_authority = matches!(run.phase, Phase::Approved | Phase::Dispatched);
        let update = sqlx::query(
            "UPDATE periodic_reminders SET revision=?,checkpoint=? WHERE wake_key=? AND revision=?
             AND (NOT ? OR EXISTS(SELECT 1 FROM authorized_periodic_reminders WHERE wake_key=?))",
        )
        .bind(run.revision)
        .bind(serde_json::to_string(run)?)
        .bind(self.key)
        .bind(previous)
        .bind(requires_authority)
        .bind(self.key)
        .execute(self.pool)
        .await?;
        ensure!(
            update.rows_affected() == 1,
            "Reminder changed, expired or paused"
        );
        Ok(())
    }
}

pub(super) async fn unfinished(pool: &SqlitePool) -> Result<Option<String>> {
    Ok(sqlx::query_scalar("SELECT p.wake_key FROM periodic_reminders p
        JOIN responsibility_runs r USING(wake_key) WHERE r.status='preparing' ORDER BY p.rowid LIMIT 1")
        .fetch_optional(pool).await?)
}

pub(super) async fn process(server: &Server, key: &str) -> Result<()> {
    let started = std::time::Instant::now();
    let result = deliver(server, key).await;
    let mut tx = server.pool.begin().await?;
    let (status, detail) = match result {
        Ok((body, receipt)) => {
            sqlx::query("UPDATE responsibility_runs SET body=?,outcome='draft' WHERE wake_key=? AND status='preparing'")
                .bind(body).bind(key).execute(&mut *tx).await?;
            ("draft", format!("Private reminder received · {receipt}"))
        }
        Err(error) => ("review", error.to_string()),
    };
    responsibility_runs::finish_on(
        &mut tx,
        key,
        status,
        &detail,
        crate::narrow(started.elapsed().as_millis() as i64),
    )
    .await?;
    tx.commit().await?;
    eprintln!("(jeeves) periodic reminder {key}: {status} — {detail}");
    Ok(())
}

async fn deliver(server: &Server, key: &str) -> Result<(String, String)> {
    let pool = &server.pool;
    let (body, revision, json, deadline): (String, i64, Option<String>, i64) = sqlx::query_as(
        "SELECT text,revision,checkpoint,deadline_ms FROM periodic_reminders WHERE wake_key=?",
    )
    .bind(key)
    .fetch_one(pool)
    .await?;
    let dir = server.settings().home.join("engine");
    let initialize = json.is_none();
    if initialize {
        jeeves_engine_local::prepare_directory(&dir)?;
    }
    let inbox = LocalInbox::open(&dir, initialize).await?;
    let execution = format!("periodic:{key}");
    let mut run: Run = match json {
        Some(raw) => serde_json::from_str(&raw)?,
        None => Run::new(
            execution.clone(),
            Assignment {
                id: key.into(),
                strategy: Strategy::Copy,
                source: body.clone(),
                inbox: inbox.id.clone(),
                destination: "private-reminder".into(),
            },
        )?,
    };
    ensure!(
        run.revision == revision
            && run.execution_id == execution
            && run.assignment.id == key
            && run.assignment.source == body
            && run.assignment.inbox == inbox.id
            && run.assignment.strategy == Strategy::Copy
            && run.assignment.destination == "private-reminder",
        "Reminder checkpoint identity mismatch"
    );
    let journal = Checkpoint { pool, key };
    let clock = || Ok(chrono::Utc::now().timestamp() as u64);
    loop {
        run.drive(
            &journal,
            &inbox,
            Some(Driver::<React>::Deterministic(copy_document)),
            clock,
        )
        .await?;
        match &run.phase {
            Phase::Delivered(receipt) => {
                return Ok((
                    inbox.read_delivered(run.prepared()?, receipt).await?,
                    receipt.id.clone(),
                ));
            }
            Phase::AwaitingApproval => {
                let op = run.prepared()?;
                ensure!(
                    op.body == body
                        && op.destination == run.assignment.destination
                        && op.inbox == inbox.id,
                    "Proposal differs from the activated reminder"
                );
                let now = clock()?;
                let validity = (u64::try_from(deadline)
                    .context("Invalid reminder deadline")?
                    .div_ceil(1000))
                .saturating_sub(now);
                ensure!(validity > 0, "Reminder deadline reached");
                run.review(&journal, run.revision, &op.digest(), true, now, validity)
                    .await?;
            }
            phase => anyhow::bail!("Unexpected periodic reminder state {phase:?}"),
        }
    }
}
