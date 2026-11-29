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
        let inserted = sqlx::query(
            "INSERT INTO chat_log(role,content,session_id,source)
             SELECT 'assistant',?,?,p.wake_key FROM periodic_runs p
             JOIN authorized_periodic_runs USING(wake_key)
             WHERE p.wake_key=? AND delivery_kind='chat' AND chat_message_id IS NULL
             AND json_extract(checkpoint,'$.phase')='Dispatched'
             AND json_extract(checkpoint,'$.reviews[#-1].valid_until')>unixepoch()",
        )
        .bind(&op.body)
        .bind(MAIN_SESSION)
        .bind(self.key)
        .execute(&mut *tx)
        .await?;
        ensure!(
            inserted.rows_affected() == 1,
            "Main-chat dispatch no longer authorized"
        );
        sqlx::query("UPDATE periodic_runs SET chat_message_id=? WHERE wake_key=?")
            .bind(inserted.last_insert_rowid())
            .bind(self.key)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn receipt(&self, op: &Operation) -> Result<Option<Receipt>> {
        let (id, matches): (Option<i64>, bool) = sqlx::query_as(
            "SELECT p.chat_message_id, EXISTS(SELECT 1 FROM chat_log c WHERE c.id=p.chat_message_id
             AND c.role='assistant' AND c.session_id=? AND c.source=p.wake_key AND c.content=?)
             FROM periodic_runs p WHERE p.wake_key=?",
        )
        .bind(MAIN_SESSION)
        .bind(&op.body)
        .bind(self.key)
        .fetch_one(self.pool)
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
