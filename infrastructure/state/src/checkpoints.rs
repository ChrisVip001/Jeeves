//! The turn-level checkpoint ledger (migration 0013, extended by 0017).
//!
//! A turn's working memory (`Vec<Message>` — assistant thoughts, tool calls, tool results)
//! normally lives only in process memory. This store writes it to disk at each tool-results
//! boundary, so a fresh process can resume the loop instead of replaying finished tools.
//! Unlike the jobs ledger (fact-only, reconcile marks without rerunning), this holds
//! **resumable state**: startup reconciliation resumes `open` rows automatically.
//!
//! Since 0017 a checkpoint also says **which run** it belongs to: resuming a task's turn is
//! resuming one attempt, and its steps are reconciled together with it.

pub(crate) const CHAT_OWNER: &str = "c.run_id IS NULL
    AND NOT EXISTS (SELECT 1 FROM task_runs r WHERE r.turn_id=c.turn_id OR (r.turn_id IS NULL AND r.id=c.turn_id))
    AND NOT EXISTS (SELECT 1 FROM agent_tasks t WHERE t.current_turn_id=c.turn_id)";

use anyhow::Result;
use sqlx::{FromRow, SqlitePool};

/// One checkpoint row: a turn's durable progress.
#[derive(Debug, Clone, FromRow)]
pub struct CheckpointRow {
    pub operation_step: i32,
    /// Versioned start input before the strategy commits its first working-memory boundary.
    pub start_input_json: Option<String>,
    pub round_id: Option<String>,
    pub round_no: Option<i32>,
    pub turn_id: String,
    pub session_id: String,
    pub user_message: String,
    /// `Vec<Message>` serialized — the loop's working memory at the last boundary.
    pub messages_json: String,
    /// How many loop iterations are already done.
    pub iterations: i32,
    /// Token usage spent before the checkpoint (resumed turns add both halves up).
    pub usage_json: String,
    /// `open` / `done` / `abandoned` / `suspended` / `waiting_jobs`.
    pub status: String,
    /// The run (task attempt) this checkpoint belongs to; `None` for a task-less turn.
    pub run_id: Option<String>,
    /// The boundary this checkpoint lands on. In P0 steps are tool calls, so this is the
    /// completed-iterations index; P1's plan steps will refine it.
    pub step_seq: i32,
    /// The plan version it belongs to (P1); `None` until a planner exists.
    pub plan_version: Option<i64>,
    pub updated_at: String,
}

/// One recovery inventory from the same database snapshot, partitioned by admitted owner.
pub struct RecoveryPlan {
    pub turns: Vec<CheckpointRow>,
    pub documents: Vec<String>,
}

/// Borrowed working-memory snapshot written atomically with its execution identity.
pub struct CheckpointWrite<'a> {
    pub turn_id: &'a str,
    pub session_id: &'a str,
    pub user_message: &'a str,
    pub messages_json: &'a str,
    pub iterations: i32,
    pub usage_json: &'a str,
    pub run_id: Option<&'a str>,
    pub round_id: Option<&'a str>,
    pub round_no: Option<i32>,
}

/// The checkpoint store. Clone is cheap (one pool handle).
#[derive(Clone)]
pub struct Checkpoints {
    pool: SqlitePool,
}

impl Checkpoints {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    /// Upsert one checkpoint: every boundary overwrites the previous one — only the newest
    /// working memory is worth resuming from.
    #[allow(clippy::too_many_arguments)]
    pub async fn save(
        &self,
        turn_id: &str,
        session_id: &str,
        user_message: &str,
        messages_json: &str,
        iterations: i32,
        usage_json: &str,
        run_id: Option<&str>,
    ) -> Result<()> {
        self.save_round(
            turn_id,
            session_id,
            user_message,
            messages_json,
            iterations,
            usage_json,
            run_id,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn save_round(
        &self,
        turn_id: &str,
        session_id: &str,
        user_message: &str,
        messages_json: &str,
        iterations: i32,
        usage_json: &str,
        run_id: Option<&str>,
        round_id: Option<&str>,
    ) -> Result<()> {
        self.save_numbered_round(CheckpointWrite {
            turn_id,
            session_id,
            user_message,
            messages_json,
            iterations,
            usage_json,
            run_id,
            round_id,
            round_no: None,
        })
        .await
    }

    /// Commit round admission and working memory together before any execution.
    pub async fn save_numbered_round(&self, checkpoint: CheckpointWrite<'_>) -> Result<()> {
        self.save_with_operations(checkpoint, &[]).await
    }

    /// Operation intent/results and the resumable boundary share one commit.
    pub async fn save_with_operations(
        &self,
        checkpoint: CheckpointWrite<'_>,
        operations: &[crate::operations::OperationSnapshot],
    ) -> Result<()> {
        let CheckpointWrite {
            turn_id,
            session_id,
            user_message,
            messages_json,
            iterations,
            usage_json,
            run_id,
            round_id,
            round_no,
        } = checkpoint;
        anyhow::ensure!(
            round_no.is_none_or(|number| number > 0),
            "Invalid checkpoint round number"
        );
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let paused = if let Some(run) = run_id {
            sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM task_pause_fences p JOIN task_runs r ON r.task_id=p.task_id WHERE r.id=?)")
                .bind(run).fetch_one(&mut *tx).await?
        } else {
            false
        };
        if let Some(run) = run_id {
            let stale:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM trigger_executions WHERE kind='cron' AND wake_key=? AND (phase!='executing' OR lease_until<=unixepoch()))").bind(run).fetch_one(&mut *tx).await?;
            anyhow::ensure!(!stale, "Cron worker no longer owns this execution");
        }
        anyhow::ensure!(
            !paused || (!operations.is_empty() && operations.iter().all(|op| op.output.is_some())),
            "Task was paused before its next execution boundary"
        );
        let saved = sqlx::query(
            "INSERT INTO turn_checkpoints
                 (turn_id, session_id, user_message, messages_json, iterations, usage_json,
                  run_id, step_seq, round_id, round_no, operation_step)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(turn_id) DO UPDATE SET
                 start_input_json = NULL,
                 session_id = excluded.session_id,
                 user_message = excluded.user_message,
                 messages_json = excluded.messages_json,
                 iterations = excluded.iterations,
                 usage_json = excluded.usage_json,
                 run_id = excluded.run_id,
                 step_seq = excluded.step_seq,
                 round_id = excluded.round_id,
                 round_no = excluded.round_no,
                 operation_step = CASE WHEN turn_checkpoints.round_id IS excluded.round_id
                    THEN max(turn_checkpoints.operation_step,excluded.operation_step) ELSE excluded.operation_step END,
                 status = CASE WHEN ? THEN 'suspended' ELSE 'open' END,
                 updated_at = datetime('now')
             WHERE (NOT ? OR (turn_checkpoints.run_id=excluded.run_id AND turn_checkpoints.round_id=excluded.round_id AND turn_checkpoints.status='suspended'))
               AND (turn_checkpoints.start_input_json IS NULL OR (
                 turn_checkpoints.run_id=excluded.run_id AND turn_checkpoints.session_id=excluded.session_id
                 AND turn_checkpoints.status='open' AND EXISTS(
                     SELECT 1 FROM task_runs r JOIN agent_tasks t ON t.id=r.task_id
                     WHERE r.id=excluded.run_id AND t.current_turn_id=excluded.turn_id
                       AND t.status='running' AND r.status='running'
                       AND NOT EXISTS(SELECT 1 FROM task_pause_fences p WHERE p.task_id=t.id)
                 )))",
        )
        .bind(turn_id)
        .bind(session_id)
        .bind(user_message)
        .bind(messages_json)
        .bind(iterations)
        .bind(usage_json)
        .bind(run_id)
        .bind(iterations)
        .bind(round_id)
        .bind(round_no)
        .bind(operations.iter().filter_map(|op| op.position.map(|p| p.step)).max().unwrap_or(0))
        .bind(paused).bind(paused)
        .execute(&mut *tx)
        .await?;
        anyhow::ensure!(
            saved.rows_affected() == 1,
            "Task admission changed before its first strategy checkpoint"
        );
        if let (Some(run), Some(number)) = (run_id, round_no) {
            let changed = sqlx::query("UPDATE agent_tasks SET rounds_used = ?, updated_at=datetime('now') WHERE id=(SELECT task_id FROM task_runs WHERE id=?)")
                .bind(number).bind(run).execute(&mut *tx).await?.rows_affected();
            anyhow::ensure!(changed == 1, "Checkpoint run has no task");
        }
        if !operations.is_empty() {
            let round = round_id
                .ok_or_else(|| anyhow::anyhow!("Operation checkpoint has no round identity"))?;
            crate::operations::checkpoint(
                &mut tx,
                turn_id,
                session_id,
                run_id,
                round,
                "checkpoint",
                operations,
            )
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Start the next round of an open task checkpoint inside the caller's transaction.
    /// Returns whether the previous round still owned the checkpoint and the task still ran this turn.
    #[allow(clippy::too_many_arguments)]
    pub async fn begin_next_round_on(
        conn: &mut sqlx::SqliteConnection,
        turn_id: &str,
        run_id: &str,
        session_id: &str,
        task_id: &str,
        previous_round: &str,
        next_round_no: i32,
        next_round_id: &str,
        messages_json: &str,
    ) -> Result<bool> {
        let changed = sqlx::query(
            "UPDATE turn_checkpoints SET round_no=?,round_id=?,messages_json=?,iterations=0,
        operation_step=0,step_seq=0,usage_json='{}',start_input_json=NULL,updated_at=datetime('now')
        WHERE turn_id=? AND run_id=? AND session_id=? AND status='open' AND round_id=?
        AND EXISTS(SELECT 1 FROM agent_tasks WHERE id=? AND current_turn_id=? AND status='running')",
        )
        .bind(next_round_no)
        .bind(next_round_id)
        .bind(messages_json)
        .bind(turn_id)
        .bind(run_id)
        .bind(session_id)
        .bind(previous_round)
        .bind(task_id)
        .bind(turn_id)
        .execute(conn)
        .await?;
        Ok(changed.rows_affected() == 1)
    }

    /// Abandon an open checkpoint only if it still matches the snapshot recovery read.
    /// Returns false when the checkpoint changed in the meantime.
    pub async fn abandon_if_unchanged(&self, row: &CheckpointRow) -> Result<bool> {
        let changed = sqlx::query(
            "UPDATE turn_checkpoints SET status='abandoned',updated_at=datetime('now')
        WHERE turn_id=? AND status='open' AND run_id IS ? AND updated_at=? AND messages_json=?",
        )
        .bind(&row.turn_id)
        .bind(&row.run_id)
        .bind(&row.updated_at)
        .bind(&row.messages_json)
        .execute(&self.pool)
        .await?;
        Ok(changed.rows_affected() > 0)
    }

    /// Turn reached an end: `status` is `done` (finished normally) or `abandoned`
    /// (the human interrupted — the checkpoint stays for the ledger, never auto-resumed).
    pub async fn finish(&self, turn_id: &str, status: &str) -> Result<()> {
        sqlx::query("UPDATE turn_checkpoints SET status = ?, updated_at = datetime('now') WHERE turn_id = ?")
            .bind(status)
            .bind(turn_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// A suspended checkpoint the human chose to continue: back to `open`, so every further
    /// boundary overwrites it normally and a crash during the resume is recovered like any other.
    pub async fn reopen(&self, turn_id: &str) -> Result<()> {
        sqlx::query(
            "UPDATE turn_checkpoints SET status = 'open', updated_at = datetime('now') WHERE turn_id = ?",
        )
        .bind(turn_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Recovery failures cannot reopen terminal tasks, revoke pauses, or stop a newer run.
    pub async fn review(&self, turn_id: &str, run_id: Option<&str>, reason: &str) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        Self::review_on(&mut tx, turn_id, run_id, reason).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn review_wait(
        &self,
        turn: &str,
        run: &str,
        status: &str,
        reason: &str,
    ) -> Result<bool> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let current: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM turn_checkpoints c JOIN task_runs r ON r.id=c.run_id JOIN agent_tasks t ON t.id=r.task_id WHERE c.turn_id=? AND c.run_id=? AND c.status=? AND r.status='waiting' AND t.current_turn_id=c.turn_id AND t.status='suspended' AND NOT EXISTS(SELECT 1 FROM task_pause_fences p WHERE p.task_id=t.id))")
            .bind(turn).bind(run).bind(status).fetch_one(&mut *tx).await?;
        if current {
            Self::review_on(&mut tx, turn, Some(run), reason).await?;
            sqlx::query("UPDATE task_input_waits SET state='cancelled' WHERE run_id=? AND turn_id=? AND state='waiting'").bind(run).bind(turn).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(current)
    }

    pub async fn review_on(
        conn: &mut sqlx::SqliteConnection,
        turn_id: &str,
        run_id: Option<&str>,
        reason: &str,
    ) -> Result<()> {
        if let Some(run_id) = run_id {
            let changed=sqlx::query("UPDATE agent_tasks SET status='needs_attention',suspend_reason=?,last_stop_reason=?,current_turn_id=NULL,updated_at=datetime('now')
                WHERE status IN ('pending','running','suspended','needs_attention')
                AND (current_turn_id IS NULL OR current_turn_id=?)
                AND NOT EXISTS(SELECT 1 FROM task_pause_fences p WHERE p.task_id=agent_tasks.id)
                AND id=(SELECT r.task_id FROM task_runs r JOIN turn_checkpoints c ON c.run_id=r.id
                    WHERE c.turn_id=? AND r.id=? AND (r.session_id IS NULL OR r.session_id=c.session_id)
                    AND (r.turn_id=c.turn_id OR (r.turn_id IS NULL AND r.id=c.turn_id))
                    AND r.id=(SELECT latest.id FROM task_runs latest WHERE latest.task_id=r.task_id ORDER BY latest.started_at DESC,latest.rowid DESC LIMIT 1))")
                .bind(reason).bind(reason).bind(turn_id).bind(turn_id).bind(run_id).execute(&mut *conn).await?.rows_affected();
            if changed == 1 {
                sqlx::query("UPDATE task_runs SET status='waiting',stop_reason=?,ended_at=datetime('now') WHERE id=? AND status IN ('running','waiting','suspended')")
                    .bind(reason).bind(run_id).execute(&mut *conn).await?;
            }
            sqlx::query("UPDATE task_job_waits SET state='cancelled' WHERE run_id=? AND turn_id=? AND state='waiting'")
                .bind(run_id).bind(turn_id).execute(&mut *conn).await?;
        }
        sqlx::query("UPDATE turn_checkpoints SET status='suspended',updated_at=datetime('now') WHERE turn_id=? AND status IN ('open','suspended','waiting_jobs','waiting_input')")
            .bind(turn_id).execute(&mut *conn).await?;
        Ok(())
    }

    /// One checkpoint by turn id — `task/resume` looks up the `suspended` row it wants to continue.
    pub async fn get(&self, turn_id: &str) -> Result<Option<CheckpointRow>> {
        Ok(sqlx::query_as::<_, CheckpointRow>(
            "SELECT turn_id, session_id, user_message, messages_json, iterations, usage_json,
                    status, run_id, step_seq, plan_version, updated_at, round_id, round_no, start_input_json, operation_step
             FROM turn_checkpoints WHERE turn_id = ?",
        )
        .bind(turn_id)
        .fetch_optional(&self.pool)
        .await?)
    }

    pub async fn is_chat_turn(&self, turn: &str) -> Result<bool> {
        Ok(sqlx::query_scalar(&format!(
            "SELECT EXISTS (SELECT 1 FROM turn_checkpoints c WHERE c.turn_id=? AND {CHAT_OWNER})"
        ))
        .bind(turn)
        .fetch_one(&self.pool)
        .await?)
    }

    /// Recoverable ordinary-chat boundaries, including legacy rows without an operation journal.
    pub async fn chat_boundaries(&self, session: &str) -> Result<Vec<CheckpointRow>> {
        Ok(sqlx::query_as(&format!("SELECT c.* FROM turn_checkpoints c WHERE c.session_id=? AND {CHAT_OWNER} AND c.status IN ('open','suspended','abandoned') ORDER BY c.rowid"))
            .bind(session).fetch_all(&self.pool).await?)
    }

    /// Human review may stop an unclaimed uncertain boundary without authorizing replay.
    pub async fn stop_chat_review(&self, row: &CheckpointRow) -> Result<bool> {
        Ok(sqlx::query(&format!("UPDATE turn_checkpoints AS c SET status='suspended' WHERE c.turn_id=? AND c.session_id=? AND {CHAT_OWNER} AND c.status='open' AND c.messages_json=?"))
            .bind(&row.turn_id).bind(&row.session_id).bind(&row.messages_json).execute(&self.pool).await?.rows_affected() == 1)
    }

    /// Startup reconciliation: all `open` checkpoints (leftovers of the last crash),
    /// oldest first — a resumed turn may itself checkpoint, so consume in order.
    /// `rowid` not `updated_at`: two checkpoints inside the same second must still keep
    /// insertion order (SQLite's datetime has one-second resolution).
    pub async fn open_rows(&self) -> Result<Vec<CheckpointRow>> {
        Self::open_on(&mut *self.pool.acquire().await?).await
    }

    pub async fn recovery_plan(&self) -> Result<RecoveryPlan> {
        let mut tx = self.pool.begin().await?;
        let turns = Self::open_on(&mut tx).await?;
        let documents = sqlx::query_scalar("SELECT d.task_id FROM active_document_runs d JOIN agent_tasks t ON t.id=d.task_id WHERE t.status='running'").fetch_all(&mut *tx).await?;
        tx.commit().await?;
        Ok(RecoveryPlan { turns, documents })
    }

    async fn open_on(conn: &mut sqlx::SqliteConnection) -> Result<Vec<CheckpointRow>> {
        Ok(sqlx::query_as::<_, CheckpointRow>(
            "SELECT turn_id, session_id, user_message, messages_json, iterations, usage_json,
                    status, run_id, step_seq, plan_version, updated_at, round_id, round_no, start_input_json, operation_step
             FROM turn_checkpoints c WHERE status='open' AND NOT EXISTS(SELECT 1 FROM trigger_executions e WHERE e.kind='cron' AND e.wake_key=c.run_id) AND NOT EXISTS(SELECT 1 FROM task_runs r WHERE r.executor='reviewed_document' AND (r.id=c.run_id OR r.turn_id=c.turn_id)) ORDER BY c.rowid ASC",
        )
        .fetch_all(conn)
        .await?)
    }
}

/// Whether an admitted task already recorded operations or an unreconciled model request.
pub async fn admission_state(
    pool: &SqlitePool,
    turn: &str,
    run: Option<&str>,
) -> sqlx::Result<(bool, bool)> {
    sqlx::query_as("SELECT EXISTS(SELECT 1 FROM tool_operations WHERE turn_id=?),
                EXISTS(SELECT 1 FROM model_requests WHERE run_id=? AND (termination='in_flight' OR (termination='interrupted' AND retry_authorized_at IS NULL)))")
        .bind(turn).bind(run).fetch_one(pool).await
}
