//! A scheduled main-chat message and its receiver-side identifier commit together.
use super::{Outcome, PeriodicJob, Receiver};
use crate::MAIN_SESSION;
use anyhow::{Result, ensure};
use jeeves_engine::workflow::{Inbox, Operation, Phase, Receipt, Run};
use sqlx::SqlitePool;

struct ChatInbox<'a> {
    pool: &'a SqlitePool,
    key: &'a str,
}

pub(super) async fn deliver(job: &mut PeriodicJob<'_>) -> Result<Outcome> {
    let inbox = ChatInbox {
        pool: &job.server.engine.pool,
        key: job.journal.key,
    };
    let run = job.drive(&inbox, "main-chat", MAIN_SESSION).await?;
    let Phase::Delivered(ref receipt) = run.phase else {
        anyhow::bail!("Unsettled main-chat delivery")
    };
    ensure!(
        inbox.receipt(run.prepared()?).await?.as_ref() == Some(receipt),
        "Main-chat delivery evidence changed"
    );
    Ok((
        "confirmed",
        format!("Delivered in main chat · {}", receipt.id),
    ))
}

impl Receiver for ChatInbox<'_> {
    async fn review(&self, _: &Run, deadline: i64) -> Result<(bool, i64)> {
        Ok((true, deadline))
    }
}

impl Inbox for ChatInbox<'_> {
    async fn publish(&self, op: &Operation) -> Result<()> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let id = jeeves_state::scheduler::publish_chat(&mut tx, self.key, &op.body, MAIN_SESSION)
            .await?;
        ensure!(id != 0, "Main-chat dispatch no longer authorized");
        jeeves_state::scheduler::set_chat_message(&mut tx, self.key, id).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn receipt(&self, op: &Operation) -> Result<Option<Receipt>> {
        let (id, matches) =
            jeeves_state::scheduler::chat_receipt(self.pool, self.key, MAIN_SESSION, &op.body)
                .await?;
        let Some(id) = id else { return Ok(None) };
        ensure!(
            matches,
            "Verify main-chat message chat:{id}; recorded delivery is missing or differs"
        );
        Ok(Some(Receipt {
            id: format!("chat:{id}"),
            operation: op.id.clone(),
            digest: op.digest(),
        }))
    }
}
