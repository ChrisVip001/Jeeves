//! One Engine checkpoint per scheduled delivery, with receiver-specific authority and evidence.
use crate::host::{AssistantHost, EventOutlet};
use anyhow::{Context, Result, ensure};
use jeeves_engine::workflow::{Assignment, Driver, Inbox, Journal, Phase, Run, Strategy};
use jeeves_engine_local::{LocalInbox, copy_document};
use jeeves_state::{responsibilities::Responsibilities, responsibility_runs};
use sqlx::SqlitePool;

mod chat;
mod feishu;
mod weekly;

struct Checkpoint<'a> {
    pool: &'a SqlitePool,
    key: &'a str,
}

impl Journal for Checkpoint<'_> {
    async fn save(&self, run: &Run, previous: i64) -> Result<()> {
        let requires_authority = matches!(
            run.phase,
            Phase::ModelPending | Phase::Approved | Phase::Dispatched
        );
        let mut tx = self.pool.begin().await?;
        let update = jeeves_state::scheduler::save_periodic_checkpoint(
            &mut tx,
            self.key,
            run.revision,
            &serde_json::to_string(run)?,
            previous,
            requires_authority,
        )
        .await?;
        ensure!(update, "Periodic work changed, expired or paused");
        if run.phase == Phase::AwaitingApproval {
            jeeves_state::scheduler::set_run_body(&mut tx, self.key, &run.prepared()?.body).await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

pub async fn unfinished(pool: &SqlitePool) -> Result<Option<String>> {
    jeeves_state::scheduler::unfinished(pool).await
}

pub async fn process(server: &dyn AssistantHost, sink: &dyn EventOutlet, key: &str) -> Result<()> {
    let lock = server.session_write_lock(&format!("periodic:{key}"));
    let _owner = lock.lock().await;
    let pending = jeeves_state::scheduler::is_preparing(server.pool(), key).await?;
    if !pending {
        return Ok(());
    }
    let started = std::time::Instant::now();
    let row = jeeves_state::scheduler::periodic_row(server.pool(), key).await?;
    let journal = Checkpoint {
        pool: server.pool(),
        key,
    };
    let result = async {
        let mut job = PeriodicJob {
            server,
            research: row.generate_report,
            journal,
            input: &row.input,
            revision: row.revision,
            checkpoint: row
                .checkpoint
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?,
            deadline: row.deadline_ms,
        };
        match (row.delivery_kind.as_str(), row.recipient.as_deref()) {
            ("draft", None) => job.private().await,
            ("chat", None) => chat::deliver(&mut job).await,
            ("feishu", Some(to)) => feishu::deliver(server, sink, &mut job, to).await,
            _ => anyhow::bail!("Invalid scheduled delivery destination"),
        }
    }
    .await;
    let (status, mut detail) = result.unwrap_or_else(|error| ("review", format!("{error:#}")));
    let mut tx = server.pool().begin().await?;
    if status == "review"
        && let Some(to) = row.recipient
    {
        let unknown = jeeves_state::scheduler::uncertain_delivery(&mut tx, key).await?;
        if let Some((id, revision, sent, message)) = unknown {
            Responsibilities::set_paused_on(
                &mut tx,
                &id,
                true,
                Some(revision),
                chrono::Utc::now().timestamp_millis(),
            )
            .await?;
            detail = if sent {
                format!(
                    "Verify Feishu delivery to {to} before resuming. Message ID: {}. {detail}",
                    message.as_deref().unwrap_or("unknown")
                )
            } else {
                format!(
                    "Verify the model request before resuming; this occurrence will not generate again. {detail}"
                )
            };
        }
    }
    jeeves_state::scheduler::keep_body(&mut tx, key, (!row.generate_report).then_some(&row.input))
        .await?;
    responsibility_runs::finish_on(
        &mut tx,
        key,
        status,
        &detail,
        crate::error::narrow(started.elapsed().as_millis() as i64),
    )
    .await?;
    tx.commit().await?;
    eprintln!("(jeeves) periodic work {key}: {status} — {detail}");
    Ok(())
}

struct PeriodicJob<'a> {
    server: &'a dyn AssistantHost,
    research: bool,
    journal: Checkpoint<'a>,
    input: &'a str,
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

impl PeriodicJob<'_> {
    async fn private(&mut self) -> Result<Outcome> {
        let dir = self.server.settings().home.join("engine");
        if self.checkpoint.is_none() {
            jeeves_engine_local::prepare_directory(&dir)?;
        }
        let inbox = LocalInbox::open(&dir, self.checkpoint.is_none()).await?;
        let run = self.drive(&inbox, &inbox.id, "private-reminder").await?;
        let Phase::Delivered(ref receipt) = run.phase else {
            anyhow::bail!("Private draft was not delivered")
        };
        ensure!(
            inbox.read_delivered(run.prepared()?, receipt).await? == self.input,
            "Private draft content mismatch"
        );
        Ok(("draft", format!("Private draft received · {}", receipt.id)))
    }

    async fn prepare(&mut self, identity: &str, destination: &str) -> Result<Run> {
        let key = self.journal.key;
        let execution = format!("periodic:{key}");
        if let Some(run) = self.checkpoint.take() {
            ensure!(
                run.revision == self.revision
                    && run.execution_id == execution
                    && run.assignment.id == key
                    && run.assignment.inbox == identity
                    && run.assignment.destination == destination
                    && if self.research {
                        matches!(run.assignment.strategy, Strategy::Generate { .. })
                    } else {
                        run.assignment.strategy == Strategy::Copy
                            && run.assignment.source == self.input
                    },
                "Periodic checkpoint identity mismatch"
            );
            return Ok(run);
        }
        ensure!(self.revision == 0, "Periodic checkpoint missing");
        if self.research {
            return weekly::generate(self, identity, destination).await;
        }
        Run::new(
            execution,
            Assignment {
                id: key.into(),
                strategy: Strategy::Copy,
                source: self.input.into(),
                inbox: identity.into(),
                destination: destination.into(),
            },
        )
    }

    async fn drive(
        &mut self,
        inbox: &impl Receiver,
        identity: &str,
        destination: &str,
    ) -> Result<Run> {
        let mut run = self.prepare(identity, destination).await?;
        let clock = || Ok(chrono::Utc::now().timestamp() as u64);
        loop {
            run.drive(
                &self.journal,
                inbox,
                Some(Driver::Deterministic(copy_document)),
                clock,
            )
            .await?;
            match run.phase {
                Phase::Delivered(_) | Phase::Denied => return Ok(run),
                Phase::AwaitingApproval => {
                    let op = run.prepared()?;
                    ensure!(
                        (self.research || op.body == self.input)
                            && op.destination == destination
                            && op.inbox == identity,
                        "Proposal differs from the scheduled delivery"
                    );
                    let digest = op.digest();
                    ensure!(
                        chrono::Utc::now().timestamp_millis() < self.deadline,
                        "Periodic delivery deadline reached"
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
                Phase::ModelPending => {
                    anyhow::bail!("Interrupted model generation has no committed draft")
                }
                ref phase => anyhow::bail!("Unexpected periodic work state {phase:?}"),
            }
        }
    }
}
