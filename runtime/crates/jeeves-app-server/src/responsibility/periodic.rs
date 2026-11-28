//! One Engine checkpoint per scheduled reminder, with receiver-specific authority and evidence.
use crate::{EventSink, Server};
use anyhow::{Context, Result, ensure};
use jeeves_engine::workflow::{Assignment, Driver, Inbox, Journal, Phase, Run, Strategy};
use jeeves_engine_local::{LocalInbox, React, copy_document};
use jeeves_state::{responsibilities::Responsibilities, responsibility_runs};
use sqlx::SqlitePool;

mod feishu;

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

pub(super) async fn process(server: &Server, sink: &EventSink, key: &str) -> Result<()> {
    let started = std::time::Instant::now();
    let (body, revision, json, deadline, recipient): (String, i64, Option<String>, i64, Option<String>) = sqlx::query_as(
        "SELECT text,revision,checkpoint,deadline_ms,recipient FROM periodic_reminders WHERE wake_key=?",
    ).bind(key).fetch_one(&server.pool).await?;
    let journal = Checkpoint {
        pool: &server.pool,
        key,
    };
    let result = async {
        let mut job = Reminder {
            journal,
            body: &body,
            revision,
            checkpoint: json.as_deref().map(serde_json::from_str).transpose()?,
            deadline,
        };
        if let Some(to) = recipient.as_deref() {
            feishu::deliver(server, sink, &mut job, to).await
        } else {
            job.private(server).await
        }
    }
    .await;
    let (status, mut detail) = result.unwrap_or_else(|error| ("review", format!("{error:#}")));
    let mut tx = server.pool.begin().await?;
    if status == "review"
        && let Some(to) = recipient
    {
        let unknown: Option<(String, i32, Option<String>)> = sqlx::query_as(
            "SELECT a.responsibility_id,w.responsibility_revision,p.message_id FROM periodic_reminders p
             JOIN responsibility_runs a USING(wake_key) JOIN wake_inbox w ON w.source_key=p.wake_key
             WHERE p.wake_key=? AND p.send_started=1",
        )
        .bind(key)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some((id, revision, message)) = unknown {
            Responsibilities::set_paused_on(
                &mut tx,
                &id,
                true,
                Some(revision),
                chrono::Utc::now().timestamp_millis(),
            )
            .await?;
            detail = format!(
                "Verify Feishu delivery to {to} before resuming. Message ID: {}. {detail}",
                message.as_deref().unwrap_or("unknown")
            );
        }
    }
    sqlx::query("UPDATE responsibility_runs SET body=? WHERE wake_key=? AND status='preparing'")
        .bind(body)
        .bind(key)
        .execute(&mut *tx)
        .await?;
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

struct Reminder<'a> {
    journal: Checkpoint<'a>,
    body: &'a str,
    revision: i64,
    checkpoint: Option<Run>,
    deadline: i64,
}

trait Receiver: Inbox {
    async fn review(&self, run: &Run, deadline: i64) -> Result<(bool, i64)>;
}

impl Receiver for LocalInbox {
    async fn review(&self, _: &Run, deadline: i64) -> Result<(bool, i64)> {
        Ok((true, deadline))
    }
}

type Outcome = (&'static str, String);

impl Reminder<'_> {
    async fn private(&mut self, server: &Server) -> Result<Outcome> {
        let dir = server.settings().home.join("engine");
        if self.checkpoint.is_none() {
            jeeves_engine_local::prepare_directory(&dir)?;
        }
        let inbox = LocalInbox::open(&dir, self.checkpoint.is_none()).await?;
        let run = self.drive(&inbox, &inbox.id, "private-reminder").await?;
        let Phase::Delivered(ref receipt) = run.phase else {
            anyhow::bail!("Private reminder was not delivered")
        };
        ensure!(
            inbox.read_delivered(run.prepared()?, receipt).await? == self.body,
            "Private reminder content mismatch"
        );
        Ok((
            "draft",
            format!("Private reminder received · {}", receipt.id),
        ))
    }

    async fn drive(
        &mut self,
        inbox: &impl Receiver,
        identity: &str,
        destination: &str,
    ) -> Result<Run> {
        let key = self.journal.key;
        let execution = format!("periodic:{key}");
        let assignment = Assignment {
            id: key.into(),
            strategy: Strategy::Copy,
            source: self.body.into(),
            inbox: identity.into(),
            destination: destination.into(),
        };
        let mut run = match self.checkpoint.take() {
            Some(run) => run,
            None => Run::new(execution.clone(), assignment.clone())?,
        };
        ensure!(
            run.revision == self.revision
                && run.execution_id == execution
                && run.assignment == assignment,
            "Reminder checkpoint identity mismatch"
        );
        let clock = || Ok(chrono::Utc::now().timestamp() as u64);
        loop {
            run.drive(
                &self.journal,
                inbox,
                Some(Driver::<React>::Deterministic(copy_document)),
                clock,
            )
            .await?;
            match run.phase {
                Phase::Delivered(_) | Phase::Denied => return Ok(run),
                Phase::AwaitingApproval => {
                    let op = run.prepared()?;
                    ensure!(
                        op.body == self.body
                            && op.destination == destination
                            && op.inbox == identity,
                        "Proposal differs from the activated reminder"
                    );
                    let digest = op.digest();
                    ensure!(
                        chrono::Utc::now().timestamp_millis() < self.deadline,
                        "Reminder deadline reached"
                    );
                    let (allow, expires) = inbox.review(&run, self.deadline).await?;
                    let now = clock()?;
                    let validity = u64::try_from(expires.min(self.deadline))
                        .context("Invalid deadline")?
                        .div_ceil(1000)
                        .saturating_sub(now);
                    ensure!(!allow || validity > 0, "Approval expired");
                    run.review(&self.journal, run.revision, &digest, allow, now, validity)
                        .await?;
                }
                ref phase => anyhow::bail!("Unexpected periodic reminder state {phase:?}"),
            }
        }
    }
}
