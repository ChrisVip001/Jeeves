//! Settle a trigger and produce its outcome/notification receipt in one transaction.
use anyhow::{Result, ensure};
use sqlx::{FromRow, SqlitePool};

pub struct ScheduleCompletion<'a> {
    pub name: &'a str,
    pub minute: &'a str,
    pub status: &'a str,
    pub detail: &'a str,
    pub output: &'a str,
    pub preview: &'a str,
    pub output_path: Option<&'a str>,
    pub notify_requested: bool,
    pub notify_target: Option<&'a str>,
}
#[derive(Debug, FromRow)]
pub struct ScheduleCompletionRow {
    pub engine_owned: bool,
    pub name: String,
    pub minute: String,
    pub status: String,
    pub detail: String,
    pub preview: String,
    pub notify_target: Option<String>,
}
#[derive(Debug, FromRow)]
pub struct ScheduleOutputRow {
    pub name: String,
    pub minute: String,
    pub output_path: String,
    pub output: String,
    pub output_revision: i64,
    pub output_checkpoint: Option<String>,
}
#[derive(Clone)]
pub struct ScheduleCompletions {
    pool: SqlitePool,
}
#[derive(FromRow, serde::Serialize)]
pub struct TriggerHistory {
    pub kind: String,
    pub occurrence: String,
    pub status: String,
    pub detail: String,
    pub duplicates: i64,
}

/// Read trigger dispositions while the resident Runtime retains its exclusive execution lock.
pub async fn history(path: &std::path::Path, name: &str) -> Result<Vec<TriggerHistory>> {
    use sqlx::Connection;
    let mut conn = sqlx::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new()
            .filename(path)
            .read_only(true),
    )
    .await?;
    Ok(sqlx::query_as("SELECT kind,occurrence,status,detail,duplicates FROM (
        SELECT 'cron' AS kind, minute AS occurrence,status,detail,0 AS duplicates,rowid AS seq FROM personal_ops_schedule_completions WHERE name=?1
        UNION ALL SELECT 'cron notification',minute,
            CASE WHEN notice_confirmed_at IS NULL THEN 'review' ELSE 'delivered' END,
            coalesce(notice_error, CASE WHEN notice_confirmed_at IS NULL THEN 'Dispatch started; verify receiver before any further action' ELSE 'Receiver acknowledged' END),0,rowid
            FROM personal_ops_schedule_completions WHERE name=?1 AND notice_started_at IS NOT NULL
        UNION ALL SELECT 'cron',minute,'skipped',reason,0,rowid FROM personal_ops_schedule_skips WHERE name=?1
        UNION ALL SELECT 'responsibility',wake_key,coalesce(outcome,status),detail,0,rowid FROM personal_ops_responsibility_runs WHERE responsibility_id=?1
        UNION ALL SELECT 'signed event',event_type||':'||event_id,'received',coalesce(disposition,'Historical receipt'),duplicates,rowid FROM personal_ops_responsibility_event_positions WHERE source=?1
    ) ORDER BY kind,seq DESC").bind(name).fetch_all(&mut conn).await?)
}

impl ScheduleCompletions {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }
    /// Claim the occurrence, queue its wake and consume the matching one-shot declaration together.
    pub async fn admit(
        &self,
        name: &str,
        minute: &str,
        prompt: &str,
        one_shot: Option<&str>,
    ) -> Result<bool> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let admitted = Self::admit_on(&mut tx, name, minute, prompt, one_shot).await?;
        if admitted {
            tx.commit().await?;
        }
        Ok(admitted)
    }
    pub async fn admit_on(
        tx: &mut sqlx::SqliteConnection,
        name: &str,
        minute: &str,
        prompt: &str,
        one_shot: Option<&str>,
    ) -> Result<bool> {
        if !crate::Schedules::claim_once_on(&mut *tx, name, minute).await? {
            return Ok(false);
        }
        if let Some(when) = one_shot
            && !crate::ScheduleJobs::remove_once_on(&mut *tx, name, when).await?
        {
            return Ok(false);
        }
        let wake = format!("schedule:{name}:{minute}");
        ensure!(
            crate::WakeInbox::wake_on(&mut *tx, &wake, name, prompt).await?
                == crate::WakeOutcome::Queued,
            "Schedule wake already exists without a matching claim; review the occurrence"
        );
        Ok(true)
    }
    pub async fn settle(&self, row: ScheduleCompletion<'_>) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        Self::settle_on(&mut tx, row).await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn settle_on(
        conn: &mut sqlx::SqliteConnection,
        row: ScheduleCompletion<'_>,
    ) -> Result<()> {
        ensure!(
            matches!(row.status, "produced" | "empty" | "needs_attention"),
            "Invalid schedule outcome"
        );
        let changed = sqlx::query(
            "UPDATE personal_ops_schedule_state SET
            last_fired_minute=CASE WHEN ?='needs_attention' THEN last_fired_minute ELSE ? END,
            claimed_minute=CASE WHEN ?='needs_attention' THEN claimed_minute ELSE NULL END,
            updated_at=strftime('%Y-%m-%dT%H:%M:%SZ','now') WHERE name=? AND claimed_minute=?",
        )
        .bind(row.status)
        .bind(row.minute)
        .bind(row.status)
        .bind(row.name)
        .bind(row.minute)
        .execute(&mut *conn)
        .await?
        .rows_affected();
        if changed == 0 {
            let status: Option<String> = sqlx::query_scalar(
                "SELECT status FROM personal_ops_schedule_completions WHERE name=? AND minute=?",
            )
            .bind(row.name)
            .bind(row.minute)
            .fetch_optional(&mut *conn)
            .await?;
            ensure!(
                status.as_deref() == Some(row.status),
                "No matching schedule claim or outcome"
            );
            return Ok(());
        } else {
            let inserted=sqlx::query("INSERT INTO personal_ops_schedule_completions(name,minute,status,detail,output,preview,output_path,notify_requested,notify_target)
                VALUES(?,?,?,?,?,?,?,?,?) ON CONFLICT DO NOTHING")
                .bind(row.name).bind(row.minute).bind(row.status).bind(row.detail).bind(row.output).bind(row.preview.chars().take(120).collect::<String>()).bind(row.output_path).bind(row.notify_requested).bind(row.notify_target)
                .execute(&mut *conn).await?.rows_affected();
            if inserted == 0 {
                let status: String = sqlx::query_scalar(
                    "SELECT status FROM personal_ops_schedule_completions WHERE name=? AND minute=?",
                )
                .bind(row.name)
                .bind(row.minute)
                .fetch_one(&mut *conn)
                .await?;
                ensure!(
                    status == row.status,
                    "Schedule outcome is immutable; human review is required"
                );
            }
        }
        if row.output_path.is_none() || row.status == "needs_attention" {
            crate::WakeInbox::settle_on(
                conn,
                &format!("schedule:{}:{}", row.name, row.minute),
                if row.status == "needs_attention" {
                    "reconcile"
                } else {
                    "delivered"
                },
            )
            .await?;
        }
        Ok(())
    }
    pub async fn pending(&self) -> Result<Vec<ScheduleCompletionRow>> {
        Ok(sqlx::query_as("SELECT name,minute,status,detail,preview,notify_target,
            EXISTS(SELECT 1 FROM trigger_executions WHERE wake_key='schedule:'||c.name||':'||c.minute AND kind='cron') AS engine_owned
            FROM personal_ops_schedule_completions c WHERE notify_requested=1 AND enqueued_at IS NULL AND notice_started_at IS NULL AND (output_path IS NULL OR output_written_at IS NOT NULL) ORDER BY rowid LIMIT 100")
            .fetch_all(&self.pool).await?)
    }
    pub async fn reserve_notice(
        &self,
        name: &str,
        minute: &str,
        target: Option<&str>,
    ) -> Result<bool> {
        Ok(sqlx::query("UPDATE personal_ops_schedule_completions SET notice_started_at=datetime('now')
            WHERE name=? AND minute=? AND notify_target IS ? AND notify_requested=1 AND enqueued_at IS NULL
            AND notice_started_at IS NULL AND (output_path IS NULL OR output_written_at IS NOT NULL)")
            .bind(name).bind(minute).bind(target).execute(&self.pool).await?.rows_affected()==1)
    }
    pub async fn record_notice(&self, name: &str, minute: &str, error: Option<&str>) -> Result<()> {
        let changed = sqlx::query("UPDATE personal_ops_schedule_completions SET notice_error=?1,
            notice_confirmed_at=CASE WHEN ?1 IS NULL THEN datetime('now') END
            WHERE name=?2 AND minute=?3 AND notice_started_at IS NOT NULL AND notice_confirmed_at IS NULL AND notice_error IS NULL")
            .bind(error).bind(name).bind(minute).execute(&self.pool).await?;
        ensure!(
            changed.rows_affected() == 1,
            "No pending notification dispatch"
        );
        Ok(())
    }
    pub async fn pending_outputs(&self) -> Result<Vec<ScheduleOutputRow>> {
        Ok(sqlx::query_as("SELECT name,minute,output_path,output,output_revision,output_checkpoint FROM personal_ops_schedule_completions WHERE output_path IS NOT NULL AND output_written_at IS NULL ORDER BY rowid LIMIT 100")
            .fetch_all(&self.pool).await?)
    }
    pub async fn save_output(
        &self,
        name: &str,
        minute: &str,
        previous: i64,
        checkpoint: &str,
        received: bool,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        let changed = sqlx::query("UPDATE personal_ops_schedule_completions SET output_revision=output_revision+1,
            output_checkpoint=?,output_written_at=CASE WHEN ? THEN datetime('now') ELSE NULL END
            WHERE name=? AND minute=? AND output_revision=? AND output_path IS NOT NULL AND output_written_at IS NULL")
            .bind(checkpoint).bind(received).bind(name).bind(minute).bind(previous)
            .execute(&mut *tx).await?.rows_affected();
        ensure!(changed == 1, "Stale file delivery checkpoint");
        if received {
            crate::WakeInbox::settle_on(&mut tx, &format!("schedule:{name}:{minute}"), "delivered")
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }
    /// Legacy clock turns used generated IDs. Only their claimed request can identify them.
    pub async fn owns_checkpoint(&self, turn: &str, session: &str, request: &str) -> Result<bool> {
        let Some(name) = session.strip_prefix("schedule:") else {
            return Ok(false);
        };
        Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM wake_inbox w JOIN personal_ops_schedule_state s ON s.name=w.target_task
            WHERE s.name=? AND w.source_key LIKE 'schedule:%' AND (w.source_key=? OR
            (w.payload=? AND (w.state='reconcile' OR w.source_key='schedule:' || s.name || ':' || s.claimed_minute))))")
            .bind(name).bind(turn).bind(request).fetch_one(&self.pool).await?)
    }

    pub async fn reconcile_unfinished_turns(&self) -> Result<u64> {
        Ok(sqlx::query("UPDATE wake_inbox SET state='reconcile',settled_at=strftime('%Y-%m-%dT%H:%M:%fZ','now')
                WHERE state='pending' AND source_key LIKE 'schedule:%' AND NOT EXISTS (SELECT 1 FROM trigger_executions e WHERE e.wake_key=wake_inbox.source_key) AND NOT EXISTS (
                    SELECT 1 FROM personal_ops_schedule_completions c WHERE c.name=wake_inbox.target_task
                        AND wake_inbox.source_key='schedule:' || c.name || ':' || c.minute
                        AND c.output_path IS NOT NULL AND c.status='produced')")
            .execute(&self.pool).await?.rows_affected())
    }
    pub async fn output_delivered(&self, name: &str, minute: &str) -> Result<bool> {
        Ok(sqlx::query_scalar("SELECT output_written_at IS NOT NULL FROM personal_ops_schedule_completions WHERE name=? AND minute=?")
            .bind(name).bind(minute).fetch_optional(&self.pool).await?.unwrap_or(false))
    }
    pub async fn enqueued(&self, name: &str, minute: &str) -> Result<()> {
        sqlx::query("UPDATE personal_ops_schedule_completions SET enqueued_at=datetime('now') WHERE name=? AND minute=? AND enqueued_at IS NULL")
            .bind(name).bind(minute).execute(&self.pool).await?;
        Ok(())
    }
    /// Explicit human acknowledgement clears the old claim; it never replays its turn.
    pub async fn acknowledge(&self, name: &str) -> Result<Option<String>> {
        let mut tx = self.pool.begin().await?;
        let minute: Option<String> = sqlx::query_scalar(
            "UPDATE personal_ops_schedule_state SET last_fired_minute=claimed_minute, claimed_minute=NULL,
             updated_at=strftime('%Y-%m-%dT%H:%M:%SZ','now') WHERE name=? AND claimed_minute IS NOT NULL AND NOT EXISTS(SELECT 1 FROM trigger_executions e
                WHERE e.wake_key='schedule:'||personal_ops_schedule_state.name||':'||personal_ops_schedule_state.claimed_minute AND e.phase!='settled')
             RETURNING last_fired_minute",
        ).bind(name).fetch_optional(&mut *tx).await?;
        let Some(minute) = minute else {
            return Ok(None);
        };
        sqlx::query("INSERT INTO personal_ops_schedule_completions(name,minute,status,detail,output,preview,notify_requested,reviewed_at)
            VALUES(?,?,'reviewed','Human reviewed the interrupted trigger; no replay requested','','',0,datetime('now')) ON CONFLICT(name,minute) DO UPDATE SET reviewed_at=datetime('now')")
            .bind(name).bind(&minute).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(Some(minute))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn acknowledgement_waits_for_a_concurrent_writer_and_settles_once() {
        let home = tempfile::tempdir().unwrap();
        let pool = crate::open(&home.path().join("state.db")).await.unwrap();
        let schedules = crate::Schedules::new(pool.clone());
        schedules.ensure("job", true, "outbox").await.unwrap();
        schedules.claim("job", "2026-11-19T08:00").await.unwrap();
        let mut writer = pool.begin().await.unwrap();
        sqlx::query("UPDATE personal_ops_schedule_state SET delivery='outbox' WHERE name='job'")
            .execute(&mut *writer)
            .await
            .unwrap();
        let rows = ScheduleCompletions::new(pool);
        let release = async {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            writer.commit().await.unwrap();
        };
        let (first, ()) = tokio::join!(rows.acknowledge("job"), release);
        assert_eq!(first.unwrap().as_deref(), Some("2026-11-19T08:00"));
        assert_eq!(rows.acknowledge("job").await.unwrap(), None);
    }
}
