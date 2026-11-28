//! A dispatched Feishu message is reconciled by remote ID. An ambiguous POST is never replayed.
use super::{Outcome, Receiver, Reminder};
use crate::{EventSink, Server};
use anyhow::{Context, Result, ensure};
use jeeves_connector::{
    config::{self, FeishuConfig},
    feishu::{self, TokenCache},
};
use jeeves_engine::workflow::{Inbox, Operation, Phase, Receipt, Run, digest};
use std::path::PathBuf;

struct FeishuInbox<'a> {
    server: &'a Server,
    sink: &'a EventSink,
    home: PathBuf,
    key: &'a str,
    to: &'a str,
    cache: TokenCache,
}

fn identity(conf: &FeishuConfig) -> Result<String> {
    Ok(digest(&[
        "feishu",
        &conf.base_url,
        &conf.app_id,
        conf.identity().map_err(anyhow::Error::msg)?,
        &conf.receive_id_type,
        &conf.app_secret,
    ]))
}

pub(super) async fn deliver(
    server: &Server,
    sink: &EventSink,
    job: &mut Reminder<'_>,
    to: &str,
) -> Result<Outcome> {
    let home = server.settings().home;
    let channel = if let Some(run) = &job.checkpoint {
        run.assignment.inbox.clone()
    } else {
        let Some(config) = config::load(&home)?.feishu.filter(|c| c.live) else {
            return Ok((
                "draft",
                "Draft saved; live Feishu delivery is disabled".into(),
            ));
        };
        identity(&config)?
    };
    let inbox = FeishuInbox {
        server,
        sink,
        home,
        key: job.journal.key,
        to,
        cache: TokenCache::default(),
    };
    let run = job.drive(&inbox, &channel, to).await?;
    match run.phase {
        Phase::Delivered(receipt) => Ok((
            "confirmed",
            format!("Feishu read-back confirmed · {}", receipt.id),
        )),
        Phase::Denied => Ok(("denied", "Feishu send approval declined or expired".into())),
        _ => anyhow::bail!("Unsettled Feishu delivery"),
    }
}

impl FeishuInbox<'_> {
    fn config(&self, op: &Operation) -> Result<FeishuConfig> {
        let config = config::load(&self.home)?
            .feishu
            .context("Feishu disconnected")?;
        ensure!(identity(&config)? == op.inbox, "Feishu account changed");
        Ok(config)
    }

    fn writable(&self, op: &Operation) -> Result<FeishuConfig> {
        let config = self.config(op)?;
        ensure!(
            config.live && config.permits(self.to),
            "Feishu recipient or live permission changed"
        );
        Ok(config)
    }
}

impl Receiver for FeishuInbox<'_> {
    async fn review(&self, run: &Run, deadline: i64) -> Result<(bool, i64)> {
        let op = run.prepared()?;
        let config = self.writable(op)?;
        let updated = sqlx::query(
            "UPDATE responsibility_runs SET body=? WHERE wake_key=?
            AND EXISTS(SELECT 1 FROM authorized_periodic_reminders WHERE wake_key=?)
            AND EXISTS(SELECT 1 FROM responsibilities WHERE id=responsibility_id AND coalesce(json_extract(budget_json,'$.tools'),1)>0)",
        )
        .bind(&run.prepared()?.body)
        .bind(self.key)
        .bind(self.key)
        .execute(&self.server.pool)
        .await?;
        ensure!(
            updated.rows_affected() == 1,
            "Reminder is no longer active or delivery exceeds budget"
        );
        let request = feishu::send_approval(&config, &self.home, self.to, &op.body)?;
        let expires = request
            .action
            .as_ref()
            .and_then(|a| a.expires_at)
            .context("Missing Feishu approval expiry")?
            * 1000;
        let broker = self
            .server
            .approval_bridge(self.key, self.sink)
            .context("Feishu requires interactive approval")?;
        let remaining = deadline
            .min(expires)
            .saturating_sub(chrono::Utc::now().timestamp_millis())
            .max(0) as u64;
        let answer = tokio::time::timeout(
            std::time::Duration::from_millis(remaining),
            broker.request(request),
        )
        .await;
        if answer.is_err() {
            let waiting = self
                .server
                .approvals
                .lock()
                .expect("approvals lock")
                .remove(self.key);
            for id in waiting.into_iter().flat_map(|w| w.into_keys()) {
                self.server.grants.pending_remove(self.key, &id).await?;
            }
        }
        Ok((answer.is_ok_and(|a| a.approved()), expires))
    }
}

impl Inbox for FeishuInbox<'_> {
    async fn publish(&self, op: &Operation) -> Result<()> {
        let config = self.writable(op)?;
        let token = feishu::access_token(&config, &self.home, &self.cache).await?;
        self.writable(op)?;
        ensure!(
            self.server.settings().approval == "on-request",
            "Feishu approval policy changed"
        );
        let mut tx = self.server.pool.begin().await?;
        let started = sqlx::query(
            "UPDATE periodic_reminders SET send_started=1 WHERE wake_key=? AND send_started=0
            AND json_extract(checkpoint,'$.phase')='Dispatched'
            AND json_extract(checkpoint,'$.reviews[#-1].valid_until')>unixepoch()
            AND EXISTS(SELECT 1 FROM authorized_periodic_reminders WHERE wake_key=?)",
        )
        .bind(self.key)
        .bind(self.key)
        .execute(&mut *tx)
        .await?;
        ensure!(
            started.rows_affected() == 1,
            "Dispatch no longer authorized"
        );
        sqlx::query("UPDATE responsibility_runs SET tools_used=1 WHERE wake_key=?")
            .bind(self.key)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        let id = feishu::send_message(&config, &token, self.to, &op.body).await?;
        let mut tx = self.server.pool.begin().await?;
        sqlx::query("UPDATE periodic_reminders SET message_id=? WHERE wake_key=?")
            .bind(&id)
            .bind(self.key)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "INSERT INTO receipts(task_id,kind,ref,status) VALUES(?,'feishu_message',?,'claimed')",
        )
        .bind(self.key)
        .bind(format!("feishu:{id}"))
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn receipt(&self, op: &Operation) -> Result<Option<Receipt>> {
        let (started, id): (bool, Option<String>) = sqlx::query_as(
            "SELECT send_started,message_id FROM periodic_reminders WHERE wake_key=?",
        )
        .bind(self.key)
        .fetch_one(&self.server.pool)
        .await?;
        if !started {
            return Ok(None);
        }
        let id = id.context("Send already attempted; no remote message ID was recorded")?;
        let config = self.config(op)?;
        let token = feishu::access_token(&config, &self.home, &self.cache).await?;
        let verified = feishu::verify_text(&config, &token, &id, self.to, &op.body).await?;
        let reference = format!("feishu:{id}");
        sqlx::query("UPDATE receipts SET status=?,observed_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE task_id=? AND kind='feishu_message' AND ref=?")
            .bind(if verified {"confirmed"} else {"failed"}).bind(self.key).bind(&reference).execute(&self.server.pool).await?;
        ensure!(
            verified,
            "Message read-back differs from the approved delivery"
        );
        Ok(Some(Receipt {
            id: reference,
            operation: op.id.clone(),
            digest: op.digest(),
        }))
    }
}
