//! The run ledger (migration 0017).
//!
//! A **run** is one execution of a task: it opens before a turn's work starts and closes when
//! that work ends. A task may be executed several times (a human pressed continue, a pause was
//! resumed, a restart re-opened it) — the runs are the account of each attempt, the task row is
//! the intent.
//!
//! `running` on boot means the process died while carrying that run. Reconciliation closes it
//! as `waiting` — **not** `failed` and never "replayed": the steps inside it decide, one by one,
//! whether a side effect landed (see `steps.rs`), and a human gets the final say.

use anyhow::Result;
use sqlx::{FromRow, SqlitePool};

pub use jeeves_engine::lifecycle::RunStatus;

/// One run row. `status` stays text: unlike the task row, nothing branches on it — it is the
/// account the human reads and the reconciler matches (`WHERE status = 'running'`).
#[derive(Debug, Clone, FromRow)]
pub struct RunRow {
    pub id: String,
    pub task_id: String,
    #[sqlx(try_from = "String")]
    pub executor: jeeves_engine::lifecycle::TaskExecutor,
    pub session_id: Option<String>,
    pub turn_id: Option<String>,
    pub status: String,
    pub rounds: i32,
    pub tokens_in: i64,
    pub tokens_out: i64,
    pub tools_ok: i64,
    pub tools_failed: i64,
    pub stop_reason: Option<String>,
    pub started_at: String,
    pub ended_at: Option<String>,
}

const COLS: &str = "id, task_id, executor, session_id, turn_id, status, rounds, tokens_in, tokens_out, \
                    tools_ok, tools_failed, stop_reason, started_at, ended_at";

/// Cumulative observations of one stable loop round (including resumed slices).
#[derive(Debug, Clone, Default, sqlx::FromRow)]
pub struct RoundAccount {
    pub tokens_in: i64,
    pub tokens_out: i64,
    pub tools_ok: i64,
    pub tools_failed: i64,
    pub wall_ms: i64,
}

/// The run store. Clone is cheap (one pool handle).
#[derive(Clone)]
pub struct Runs {
    pool: SqlitePool,
}

impl Runs {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    /// Open a run. `id` is chosen by the caller: `<turn_id>#<round>` — unique by construction,
    /// and the id itself says which turn and which round it belongs to.
    pub async fn start(
        &self,
        id: &str,
        task_id: &str,
        session_id: Option<&str>,
        turn_id: Option<&str>,
    ) -> Result<()> {
        sqlx::query(
            "INSERT INTO task_runs (id, task_id, session_id, turn_id) VALUES (?, ?, ?, ?)
             ON CONFLICT(id) DO NOTHING",
        )
        .bind(id)
        .bind(task_id)
        .bind(session_id)
        .bind(turn_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Open a run bound explicitly to an executor and `StrategyKind`.
    pub async fn start_with_strategy(
        &self,
        id: &str,
        task_id: &str,
        session_id: Option<&str>,
        turn_id: Option<&str>,
        executor: jeeves_engine::lifecycle::TaskExecutor,
        strategy: jeeves_engine::domain::StrategyKind,
    ) -> Result<()> {
        sqlx::query(
            "INSERT INTO task_runs (id, task_id, session_id, turn_id, executor, strategy)
             VALUES (?, ?, ?, ?, ?, ?)
             ON CONFLICT(id) DO NOTHING",
        )
        .bind(id)
        .bind(task_id)
        .bind(session_id)
        .bind(turn_id)
        .bind(executor.as_str())
        .bind(strategy.as_str())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Deterministic snapshot of active runs, unsettled operations, and unexpired leases.
    pub async fn active_snapshot(
        &self,
        drain_epoch: i32,
    ) -> Result<jeeves_engine::strategy::IdleSnapshot> {
        let active_runs: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM task_runs WHERE status = 'running'")
                .fetch_one(&self.pool)
                .await?;
        let pending_operations: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM tool_operations WHERE status = 'intent'")
                .fetch_one(&self.pool)
                .await?;
        let active_leases: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM task_leases WHERE expires_at > unixepoch()")
                .fetch_one(&self.pool)
                .await?;
        let active_runs = i32::try_from(active_runs).unwrap_or(i32::MAX);
        let pending_operations = i32::try_from(pending_operations).unwrap_or(i32::MAX);
        let active_leases = i32::try_from(active_leases).unwrap_or(i32::MAX);
        Ok(jeeves_engine::strategy::IdleSnapshot {
            active_runs,
            pending_operations,
            active_leases,
            drain_epoch,
            idle: active_runs == 0 && pending_operations == 0 && active_leases == 0,
        })
    }

    /// Restore the same interrupted attempt without erasing its counters.
    /// A terminal attempt cannot be reopened by a stale checkpoint.
    /// The task's most recent run with its checkpoint messages and whether a strategy turn is live.
    pub async fn latest_with_checkpoint_on(
        conn: &mut sqlx::SqliteConnection,
        task_id: &str,
    ) -> Result<Option<(String, Option<String>, bool)>> {
        Ok(sqlx::query_as(
            "SELECT r.id,c.messages_json,(r.executor='react' AND r.turn_id IS NOT NULL AND r.status IN ('running','waiting','suspended'))
         FROM task_runs r LEFT JOIN turn_checkpoints c ON c.run_id=r.id AND c.turn_id=coalesce(r.turn_id,r.id)
         WHERE r.task_id=? ORDER BY r.started_at DESC,r.rowid DESC LIMIT 1",
        )
        .bind(task_id)
        .fetch_optional(conn)
        .await?)
    }

    pub async fn reopen(&self, id: &str) -> Result<bool> {
        Ok(sqlx::query(
            "UPDATE task_runs SET status = 'running', ended_at = NULL, stop_reason = NULL
             WHERE id = ? AND status IN ('running', 'waiting', 'suspended')
             AND id=(SELECT latest.id FROM task_runs latest WHERE latest.task_id=task_runs.task_id ORDER BY latest.started_at DESC,latest.rowid DESC LIMIT 1)",
        )
        .bind(id)
        .execute(&self.pool)
        .await?
        .rows_affected()
            == 1)
    }

    /// Add one round's numbers to the run's account. Called at every round boundary, so a
    /// crash leaves "how much this run already spent" behind.
    pub async fn add_round(
        &self,
        id: &str,
        tokens_in: i64,
        tokens_out: i64,
        tools_ok: i64,
        tools_failed: i64,
    ) -> Result<()> {
        sqlx::query(
            "UPDATE task_runs SET rounds = rounds + 1, tokens_in = tokens_in + ?,
             tokens_out = tokens_out + ?, tools_ok = tools_ok + ?, tools_failed = tools_failed + ?
             WHERE id = ?",
        )
        .bind(tokens_in.max(0))
        .bind(tokens_out.max(0))
        .bind(tools_ok.max(0))
        .bind(tools_failed.max(0))
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn round_account(&self, run_id: &str, round_id: &str) -> Result<RoundAccount> {
        Ok(sqlx::query_as("SELECT tokens_in, tokens_out, tools_ok, tools_failed, wall_ms FROM run_round_accounts WHERE run_id = ? AND round_id = ?")
            .bind(run_id).bind(round_id).fetch_optional(&self.pool).await?.unwrap_or_default())
    }

    /// Task totals, run totals and the round watermark commit together. Re-observing a
    /// recovered round charges only the new cumulative delta, never its checkpointed prefix.
    pub async fn account_round(
        &self,
        run_id: &str,
        round_id: &str,
        current: &RoundAccount,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("INSERT INTO run_round_accounts (run_id, round_id) VALUES (?, ?) ON CONFLICT DO NOTHING")
            .bind(run_id).bind(round_id).execute(&mut *tx).await?;
        let previous: RoundAccount = sqlx::query_as("SELECT tokens_in, tokens_out, tools_ok, tools_failed, wall_ms FROM run_round_accounts WHERE run_id = ? AND round_id = ?")
            .bind(run_id).bind(round_id).fetch_one(&mut *tx).await?;
        let input = current.tokens_in.saturating_sub(previous.tokens_in).max(0);
        let output = current
            .tokens_out
            .saturating_sub(previous.tokens_out)
            .max(0);
        let ok = current.tools_ok.saturating_sub(previous.tools_ok).max(0);
        let failed = current
            .tools_failed
            .saturating_sub(previous.tools_failed)
            .max(0);
        let wall = current.wall_ms.saturating_sub(previous.wall_ms).max(0);
        sqlx::query("UPDATE agent_tasks SET spent_tokens = spent_tokens + ?, spent_tools = spent_tools + ?, spent_wall_ms = spent_wall_ms + ?, updated_at = datetime('now') WHERE id = (SELECT task_id FROM task_runs WHERE id = ?)")
            .bind(input.saturating_add(output)).bind(ok.saturating_add(failed)).bind(wall).bind(run_id).execute(&mut *tx).await?;
        sqlx::query("UPDATE task_runs SET tokens_in = tokens_in + ?, tokens_out = tokens_out + ?, tools_ok = tools_ok + ?, tools_failed = tools_failed + ?, rounds = (SELECT COUNT(*) FROM run_round_accounts WHERE run_id = ?) WHERE id = ?")
            .bind(input).bind(output).bind(ok).bind(failed).bind(run_id).bind(run_id).execute(&mut *tx).await?;
        sqlx::query("UPDATE run_round_accounts SET tokens_in = MAX(tokens_in, ?), tokens_out = MAX(tokens_out, ?), tools_ok = MAX(tools_ok, ?), tools_failed = MAX(tools_failed, ?), wall_ms = MAX(wall_ms, ?) WHERE run_id = ? AND round_id = ?")
            .bind(current.tokens_in.max(0)).bind(current.tokens_out.max(0)).bind(current.tools_ok.max(0)).bind(current.tools_failed.max(0)).bind(current.wall_ms.max(0)).bind(run_id).bind(round_id).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }

    /// A repeated terminal verdict preserves its original evidence. A different verdict is refused.
    pub async fn close(&self, id: &str, status: RunStatus, reason: Option<&str>) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        Self::close_on(&mut tx, id, status, reason).await?;
        tx.commit().await?;
        Ok(())
    }

    pub(crate) async fn close_on(
        conn: &mut sqlx::SqliteConnection,
        id: &str,
        status: RunStatus,
        reason: Option<&str>,
    ) -> Result<()> {
        let task:Option<String> = sqlx::query_scalar(
            "UPDATE task_runs SET status=?1,stop_reason=?2,ended_at=datetime('now') WHERE id=?3 AND status IN ('running','waiting','suspended') AND (status<>?1 OR stop_reason IS NOT ?2) RETURNING task_id"
        ).bind(status.as_str()).bind(reason).bind(id).fetch_optional(&mut *conn).await?;
        if let Some(task) = task {
            let kind = match status {
                RunStatus::Completed | RunStatus::Failed | RunStatus::Cancelled => "run_finished",
                RunStatus::Running | RunStatus::Waiting | RunStatus::Suspended => {
                    "run_state_changed"
                }
            };
            crate::Events::append_on(conn, &task, Some(id), kind, Some(status.as_str())).await?;
        } else {
            let existing: Option<String> =
                sqlx::query_scalar("SELECT status FROM task_runs WHERE id=?")
                    .bind(id)
                    .fetch_optional(conn)
                    .await?;
            anyhow::ensure!(
                existing.as_deref() == Some(status.as_str()),
                "Cannot replace a terminal or missing run"
            );
        }
        Ok(())
    }

    pub async fn get(&self, id: &str) -> Result<Option<RunRow>> {
        Ok(
            sqlx::query_as::<_, RunRow>(&format!("SELECT {COLS} FROM task_runs WHERE id = ?"))
                .bind(id)
                .fetch_optional(&self.pool)
                .await?,
        )
    }

    /// Preserve terminal outcomes when an older unfinished attempt is superseded.
    pub async fn supersede(&self, id: &str) -> Result<()> {
        sqlx::query("UPDATE task_runs SET status='suspended',stop_reason='Superseded by a newer task execution',ended_at=datetime('now') WHERE id=? AND status IN ('running','waiting','suspended')")
            .bind(id).execute(&self.pool).await?;
        Ok(())
    }

    /// Resolve execution identity without assuming run and turn identifiers are equal.
    pub async fn for_turn(&self, turn_id: &str) -> Result<Option<RunRow>> {
        let mut rows = sqlx::query_as::<_, RunRow>(&format!(
            "SELECT {COLS} FROM task_runs WHERE turn_id=? OR (turn_id IS NULL AND id=?) LIMIT 2"
        ))
        .bind(turn_id)
        .bind(turn_id)
        .fetch_all(&self.pool)
        .await?;
        anyhow::ensure!(rows.len() <= 1, "Turn has ambiguous task run bindings");
        Ok(rows.pop())
    }

    /// One task's runs, newest first — the card's "executed N times" and the detail panel.
    pub async fn list_by_task(&self, task_id: &str, limit: i64) -> Result<Vec<RunRow>> {
        Ok(sqlx::query_as::<_, RunRow>(&format!(
            "SELECT {COLS} FROM task_runs WHERE task_id = ?
             ORDER BY started_at DESC, rowid DESC LIMIT ?"
        ))
        .bind(task_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?)
    }

    /// How many times this task has been executed (finished or not).
    pub async fn count_by_task(&self, task_id: &str) -> Result<i64> {
        Ok(
            sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM task_runs WHERE task_id = ?")
                .bind(task_id)
                .fetch_one(&self.pool)
                .await?,
        )
    }

    /// Startup reconciliation: runs left `running` belong to a dead process. Oldest first —
    /// the caller needs them in order to walk their steps.
    pub async fn open_runs(&self) -> Result<Vec<RunRow>> {
        Ok(sqlx::query_as::<_, RunRow>(&format!(
            "SELECT {COLS} FROM task_runs WHERE status = 'running'
             AND NOT EXISTS(SELECT 1 FROM trigger_executions e WHERE e.kind='cron' AND e.wake_key=task_runs.id)
             AND executor='react'
             ORDER BY started_at ASC, rowid ASC"
        ))
        .fetch_all(&self.pool)
        .await?)
    }
}

pub async fn load_binding(pool: &SqlitePool, run: &str) -> sqlx::Result<Option<Option<String>>> {
    sqlx::query_scalar("SELECT binding FROM run_model_routes WHERE run_id=?")
        .bind(run)
        .fetch_optional(pool)
        .await
}

pub async fn store_binding(pool: &SqlitePool, run: &str, binding: &str) -> sqlx::Result<bool> {
    Ok(sqlx::query("INSERT INTO run_model_routes(run_id,binding) VALUES(?,?)
        ON CONFLICT(run_id) DO UPDATE SET binding=excluded.binding WHERE run_model_routes.binding=excluded.binding")
        .bind(run).bind(binding).execute(pool).await?.rows_affected() == 1)
}
