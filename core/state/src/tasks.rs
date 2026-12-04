//! The task ledger (migration 0017).
//!
//! A goal used to be a string in process memory: gone on restart, unsuspendable by nature.
//! 0014 made it a row; 0017 makes that row an **entity that stands on its own**:
//!
//! * a task may belong to no session at all (`session_id` is nullable);
//! * the same intent may be executed in several runs (the row outlives each run);
//! * "done" is decided by measurable facts — the row carries the acceptance conditions,
//!   the latest measured verdict, the budget, and how much has been spent.
//!
//! `needs_attention` is the honest middle state: the verifier failed, the budget ran out, or a
//! side effect never landed. It is **non-terminal** — a human can still confirm, continue, or
//! cancel it. `done` is never written on a "the model says so" basis alone.

use anyhow::Result;
use sqlx::{FromRow, SqlitePool};

pub use jeeves_kernel::lifecycle::TaskStatus;

/// One task row: what the human asked for, how it is judged, and how far it got.
#[derive(Debug, Clone, FromRow)]
pub struct TaskRow {
    pub parent_task_id: Option<String>,
    pub id: String,
    /// `None` = a task that belongs to no conversation.
    pub session_id: Option<String>,
    pub title: String,
    /// The optional judge condition. File and tool acceptance checks can also require more rounds.
    pub goal_condition: Option<String>,
    /// A "done when" line the model drafted for this task. It is inert: only `confirm_goal_draft`,
    /// reached by a human, can turn it into `goal_condition`.
    pub goal_draft: Option<String>,
    /// Acceptance conditions as JSON (`[{"kind":"fileExists","path":"report.md"}]`).
    pub acceptance_json: String,
    pub evidence_only: bool,
    /// The latest measured verdict per condition, same order as `acceptance_json`.
    pub checks_json: String,
    /// Budget as JSON (`{"wallMs":…,"tokens":…,"tools":…}`); absent keys = no cap.
    pub budget_json: String,
    pub spent_wall_ms: i64,
    pub spent_tokens: i64,
    pub spent_tools: i64,
    /// The task's own working directory — the boundary for verification and writes.
    pub cwd: Option<String>,
    #[sqlx(try_from = "String")]
    pub status: TaskStatus,
    pub rounds_used: i32,
    pub max_rounds: i32,
    /// The declared model tier (fast / chat / reasoning); `None` = decide per turn.
    pub tier: Option<String>,
    /// The turn carrying this task right now (a heartbeat; cleared when it ends).
    pub current_turn_id: Option<String>,
    pub suspend_reason: Option<String>,
    /// Why it stopped last time (verification failed / over budget / judge broke down).
    pub last_stop_reason: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub finished_at: Option<String>,
}

const COLS: &str = "parent_task_id, id, session_id, title, goal_condition, goal_draft, acceptance_json, (evidence_reads IS NOT NULL OR evidence_bindings IS NOT NULL) AS evidence_only, checks_json, \
                    budget_json, spent_wall_ms, spent_tokens, spent_tools, cwd, status, \
                    rounds_used, max_rounds, tier, current_turn_id, suspend_reason, \
                    last_stop_reason, created_at, updated_at, finished_at";

/// What `create` needs: a struct instead of nine positional arguments — the call sites read
/// as "this task has these properties", and a new field cannot silently land in the wrong slot.
#[derive(Debug, Clone)]
pub struct NewTask<'a> {
    pub id: &'a str,
    pub session_id: Option<&'a str>,
    pub title: &'a str,
    pub goal_condition: Option<&'a str>,
    /// The model's drafted "done when" line; it stays inert until a human confirms it.
    pub goal_draft: Option<&'a str>,
    pub acceptance_json: &'a str,
    pub budget_json: &'a str,
    pub cwd: Option<&'a str>,
    pub max_rounds: i32,
    pub tier: Option<&'a str>,
}

impl<'a> NewTask<'a> {
    /// The caller supplies the round cap. Goal, workspace, acceptance and budget overrides are optional.
    pub fn new(id: &'a str, title: &'a str, max_rounds: i32) -> Self {
        Self {
            id,
            title,
            max_rounds,
            session_id: None,
            goal_condition: None,
            goal_draft: None,
            cwd: None,
            tier: None,
            acceptance_json: "[]",
            budget_json: "{}",
        }
    }
}

sqlite_store! {
    /// The task store. Clone is cheap (one pool handle).
    Tasks
}

impl Tasks {
    /// Insert a new task. There is no "one active task per session" rule any more: the same
    /// session may hold several, and a task may hold no session at all.
    pub async fn create(&self, task: NewTask<'_>) -> Result<()> {
        self.create_with_parent(task, None).await
    }

    pub async fn create_with_parent(&self, task: NewTask<'_>, parent: Option<&str>) -> Result<()> {
        Self::insert(&mut *self.pool.acquire().await?, task, parent).await
    }

    pub async fn insert(
        conn: &mut sqlx::SqliteConnection,
        task: NewTask<'_>,
        parent: Option<&str>,
    ) -> Result<()> {
        sqlx::query(
            "INSERT INTO agent_tasks
                 (id, session_id, title, goal_condition, goal_draft, acceptance_json, budget_json,
                  cwd, max_rounds, tier, parent_task_id)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(task.id)
        .bind(task.session_id)
        .bind(task.title)
        .bind(task.goal_condition)
        .bind(task.goal_draft)
        .bind(task.acceptance_json)
        .bind(task.budget_json)
        .bind(task.cwd)
        .bind(task.max_rounds)
        .bind(task.tier)
        .bind(parent)
        .execute(conn)
        .await?;
        Ok(())
    }

    pub async fn get(&self, id: &str) -> Result<Option<TaskRow>> {
        Ok(
            sqlx::query_as::<_, TaskRow>(&format!("SELECT {COLS} FROM agent_tasks WHERE id = ?"))
                .bind(id)
                .fetch_optional(&self.pool)
                .await?,
        )
    }

    /// The session's newest non-terminal task, when there is one. Several may be open —
    /// the card shows the newest, `task/list` shows all.
    pub async fn active(&self, session_id: &str) -> Result<Option<TaskRow>> {
        Ok(sqlx::query_as::<_, TaskRow>(&format!(
            "SELECT {COLS} FROM agent_tasks
             WHERE session_id = ? AND status IN ('pending', 'running', 'suspended', 'needs_attention')
             AND NOT EXISTS(SELECT 1 FROM active_document_runs d WHERE d.task_id=agent_tasks.id)
             AND NOT EXISTS(SELECT 1 FROM task_dispatch d WHERE d.task_id=agent_tasks.id)
             AND NOT EXISTS(SELECT 1 FROM task_dependencies d WHERE d.task_id=agent_tasks.id)
             AND NOT EXISTS(SELECT 1 FROM personal_ops_responsibility_predecessors w WHERE w.task_id=agent_tasks.id)
             AND NOT EXISTS(SELECT 1 FROM task_pause_fences p WHERE p.task_id=agent_tasks.id)
             ORDER BY created_at DESC, rowid DESC LIMIT 1"
        ))
        .bind(session_id)
        .fetch_optional(&self.pool)
        .await?)
    }

    /// The session's most recent task **whatever its state** — open ones beat closed ones,
    /// then newest first.
    ///
    /// `active` is for "what is running now"; the card needs "what happened here last".
    /// Using `active` there made a finished task vanish at the exact moment it became worth
    /// reading: the verdicts it passed and the files it produced are the answer to
    /// "did it actually do it", and they must survive `done`.
    pub async fn latest(&self, session_id: &str) -> Result<Option<TaskRow>> {
        Ok(sqlx::query_as::<_, TaskRow>(&format!(
            "SELECT {COLS} FROM agent_tasks
             WHERE session_id = ?
             ORDER BY CASE WHEN status IN ('pending', 'running', 'suspended', 'needs_attention')
                           THEN 0 ELSE 1 END,
                      created_at DESC, rowid DESC
             LIMIT 1"
        ))
        .bind(session_id)
        .fetch_optional(&self.pool)
        .await?)
    }

    /// The task a turn is currently carrying (the heartbeat side of `current_turn_id`).
    pub async fn by_turn(&self, turn_id: &str) -> Result<Option<TaskRow>> {
        Ok(sqlx::query_as::<_, TaskRow>(&format!(
            "SELECT {COLS} FROM agent_tasks WHERE current_turn_id = ?"
        ))
        .bind(turn_id)
        .fetch_optional(&self.pool)
        .await?)
    }

    /// Every non-terminal task, across sessions — boot restores their goals into the runner.
    pub async fn list_active(&self) -> Result<Vec<TaskRow>> {
        Ok(sqlx::query_as::<_, TaskRow>(&format!(
            "SELECT {COLS} FROM agent_tasks
             WHERE status IN ('pending', 'running', 'suspended', 'needs_attention')
             ORDER BY created_at ASC"
        ))
        .fetch_all(&self.pool)
        .await?)
    }

    /// Newest first — the dashboard's task panel.
    pub async fn list(&self, limit: i64) -> Result<Vec<TaskRow>> {
        Ok(sqlx::query_as::<_, TaskRow>(&format!(
            "SELECT {COLS} FROM agent_tasks ORDER BY created_at DESC, rowid DESC LIMIT ?"
        ))
        .bind(limit)
        .fetch_all(&self.pool)
        .await?)
    }

    /// The newest tasks owned by one conversation, even when other sessions are busy.
    pub async fn list_for_session(&self, session_id: &str, limit: i64) -> Result<Vec<TaskRow>> {
        Ok(sqlx::query_as::<_, TaskRow>(&format!(
            "SELECT {COLS} FROM agent_tasks WHERE session_id = ?
             ORDER BY created_at DESC, rowid DESC LIMIT ?"
        ))
        .bind(session_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn page(&self, cursor: Option<&str>, limit: i64) -> Result<Vec<TaskRow>> {
        let Some(cursor) = cursor else {
            return self.list(limit).await;
        };
        Ok(sqlx::query_as::<_,TaskRow>(&format!("SELECT {COLS} FROM agent_tasks WHERE (created_at,rowid)<(SELECT created_at,rowid FROM agent_tasks WHERE id=?) ORDER BY created_at DESC,rowid DESC LIMIT ?")).bind(cursor).bind(limit).fetch_all(&self.pool).await?)
    }

    /// A run starts carrying this task.
    pub async fn set_running(&self, id: &str, turn_id: &str) -> Result<()> {
        let changed=sqlx::query(
            "UPDATE agent_tasks SET status = 'running', current_turn_id = ?, suspend_reason = NULL,
             updated_at = datetime('now') WHERE id = ? AND NOT EXISTS(SELECT 1 FROM task_pause_fences WHERE task_id=agent_tasks.id)",
        )
        .bind(turn_id)
        .bind(id)
        .execute(&self.pool)
        .await?.rows_affected();
        anyhow::ensure!(changed == 1, "Task is unavailable or paused by the user");
        Ok(())
    }

    /// The carrying run ended (whatever its verdict); the row stays as it is.
    pub async fn clear_turn(&self, id: &str) -> Result<()> {
        sqlx::query(
            "UPDATE agent_tasks SET current_turn_id = NULL, updated_at = datetime('now') WHERE id = ?",
        )
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The goal loop consumed another round — the human sees how much has been spent.
    pub async fn record_round(&self, id: &str, rounds: i32) -> Result<()> {
        sqlx::query(
            "UPDATE agent_tasks SET rounds_used = ?, updated_at = datetime('now') WHERE id = ?",
        )
        .bind(rounds)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Accumulate what one round cost. Called once per round with that round's numbers —
    /// the row is the running total, so a restart never loses the spent half.
    pub async fn add_spent(&self, id: &str, wall_ms: i64, tokens: i64, tools: i64) -> Result<()> {
        sqlx::query(
            "UPDATE agent_tasks SET spent_wall_ms = spent_wall_ms + ?,
             spent_tokens = spent_tokens + ?, spent_tools = spent_tools + ?,
             updated_at = datetime('now') WHERE id = ?",
        )
        .bind(wall_ms.max(0))
        .bind(tokens.max(0))
        .bind(tools.max(0))
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Replace the latest measured verdict list (one JSON array, same order as the conditions).
    /// The `/goal` door: change the condition on the live task (the only place a goal lives).
    pub async fn set_goal(&self, id: &str, condition: Option<&str>) -> Result<()> {
        sqlx::query(
            "UPDATE agent_tasks SET goal_condition = ?, updated_at = datetime('now') WHERE id = ?",
        )
        .bind(condition)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Take the human's answer on the drafted "done when" line. `accept` promotes the draft to
    /// the live goal condition; either way the draft is cleared, so a card never asks twice.
    /// Returns false when there was no draft to answer, or the row already has a goal.
    pub async fn confirm_goal_draft(&self, id: &str, accept: bool) -> Result<bool> {
        Self::answer_goal_on(&mut *self.pool.acquire().await?, id, accept).await
    }

    pub async fn answer_goal_on(
        conn: &mut sqlx::SqliteConnection,
        id: &str,
        accept: bool,
    ) -> Result<bool> {
        let sql = if accept {
            "UPDATE agent_tasks SET goal_condition=goal_draft, goal_draft=NULL,
             updated_at=datetime('now') WHERE id=? AND goal_draft IS NOT NULL AND goal_condition IS NULL"
        } else {
            "UPDATE agent_tasks SET goal_draft=NULL, updated_at=datetime('now')
             WHERE id=? AND goal_draft IS NOT NULL"
        };
        let changed = sqlx::query(sql)
            .bind(id)
            .execute(conn)
            .await?
            .rows_affected();
        Ok(changed == 1)
    }

    /// Cancel the latest active execution, including tasks still waiting for their first run.
    pub async fn cancel(&self, task: &str, reason: &str) -> Result<()> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let state: String = sqlx::query_scalar("SELECT status FROM agent_tasks WHERE id=?")
            .bind(task)
            .fetch_one(&mut *tx)
            .await?;
        let state = TaskStatus::try_from(state).map_err(anyhow::Error::msg)?;
        if state == TaskStatus::Cancelled {
            return Ok(());
        }
        anyhow::ensure!(state.is_open(), "Task already ended");
        let owner: Option<(String,String)> = sqlx::query_as(
            "SELECT id,status FROM task_runs WHERE task_id=? ORDER BY started_at DESC,rowid DESC LIMIT 1"
        ).bind(task).fetch_optional(&mut *tx).await?;
        let run = owner
            .as_ref()
            .filter(|(_, status)| matches!(status.as_str(), "running" | "waiting" | "suspended"))
            .map(|(id, _)| id.as_str());
        Self::finish_run_on(
            &mut tx,
            task,
            TaskStatus::Cancelled,
            Some(reason),
            run,
            None,
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Terminal state: `done` / `failed` / `cancelled`. Closes the row and stamps the time.
    pub async fn finish(&self, id: &str, status: TaskStatus) -> Result<()> {
        self.finish_with_reason(id, status, None).await
    }

    pub async fn finish_with_reason(
        &self,
        id: &str,
        status: TaskStatus,
        reason: Option<&str>,
    ) -> Result<()> {
        self.finish_run(id, status, reason, None).await
    }

    /// Close an exact execution with its task and completion receipt in one commit.
    pub async fn finish_run(
        &self,
        id: &str,
        status: TaskStatus,
        reason: Option<&str>,
        run_id: Option<&str>,
    ) -> Result<()> {
        self.finish_run_with_summary(id, status, reason, run_id, None)
            .await
    }

    /// Add the worker's user-visible result only to the owner's new chat receipt.
    /// External notification payloads and historical completions retain their original content.
    pub async fn finish_run_with_summary(
        &self,
        id: &str,
        status: TaskStatus,
        reason: Option<&str>,
        run_id: Option<&str>,
        summary: Option<&str>,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        Self::finish_run_on(&mut tx, id, status, reason, run_id, summary).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn finish_run_on(
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        id: &str,
        status: TaskStatus,
        reason: Option<&str>,
        run_id: Option<&str>,
        summary: Option<&str>,
    ) -> Result<()> {
        let run_status = status.terminal_run().ok_or_else(||anyhow::anyhow!(
            "finish only takes terminal states; got {status} (for anything else use suspend / needs_attention)"
        ))?;
        if let Some(run_id) = run_id {
            let owner:Option<(String,String,bool)> = sqlx::query_as(
                "SELECT t.status,r.status,EXISTS(SELECT 1 FROM task_pause_fences WHERE task_id=t.id)
                 FROM agent_tasks t JOIN task_runs r ON r.task_id=t.id WHERE t.id=? AND r.id=?
                 AND (t.current_turn_id IS NULL OR t.current_turn_id=coalesce(r.turn_id,r.id))
                 AND r.id=(SELECT latest.id FROM task_runs latest WHERE latest.task_id=t.id ORDER BY latest.started_at DESC,latest.rowid DESC LIMIT 1)")
                .bind(id).bind(run_id).fetch_optional(&mut **tx).await?;
            let (current, attempt, paused) = owner
                .ok_or_else(|| anyhow::anyhow!("Task completion does not own the current run"))?;
            let current = TaskStatus::try_from(current).map_err(anyhow::Error::msg)?;
            if current == status && attempt == run_status.as_str() {
                return Ok(());
            }
            anyhow::ensure!(
                current.is_open() && (!paused || status == TaskStatus::Cancelled),
                "Task is terminal or paused by the user"
            );
            anyhow::ensure!(
                matches!(attempt.as_str(), "running" | "waiting" | "suspended"),
                "Task completion cannot replace a terminal run"
            );
            if status == TaskStatus::Done {
                crate::operations::require_settled(tx, run_id).await?;
            }
            crate::Runs::close_on(tx, run_id, run_status, reason).await?;
        }

        if let Some(run) = run_id {
            sqlx::query("UPDATE agent_tasks SET current_turn_id=(SELECT COALESCE(turn_id,id) FROM task_runs WHERE id=?) WHERE id=? AND current_turn_id IS NULL")
                .bind(run).bind(id).execute(&mut **tx).await?;
        }
        if status == TaskStatus::Cancelled {
            sqlx::query(
                "UPDATE task_runs SET status='cancelled',stop_reason=?,ended_at=datetime('now')
                WHERE task_id=? AND status IN ('running','waiting','suspended')",
            )
            .bind(reason)
            .bind(id)
            .execute(&mut **tx)
            .await?;
            sqlx::query("UPDATE turn_checkpoints SET status='abandoned',updated_at=datetime('now')
                WHERE (run_id IN (SELECT id FROM task_runs WHERE task_id=?1) OR (run_id IS NULL AND turn_id=(SELECT current_turn_id FROM agent_tasks WHERE id=?1))) AND status IN ('open','suspended','waiting_input','waiting_jobs')")
                .bind(id).execute(&mut **tx).await?;
            sqlx::query(
                "UPDATE task_job_waits SET state='cancelled' WHERE task_id=? AND state='waiting'",
            )
            .bind(id)
            .execute(&mut **tx)
            .await?;
            sqlx::query(
                "UPDATE task_input_waits SET state='cancelled' WHERE task_id=? AND state='waiting'",
            )
            .bind(id)
            .execute(&mut **tx)
            .await?;
            sqlx::query("DELETE FROM task_pause_fences WHERE task_id=?")
                .bind(id)
                .execute(&mut **tx)
                .await?;
        }
        if status == TaskStatus::Done {
            crate::verification::Verifications::require_completion(tx, id, run_id).await?;
        }
        let previous_completion = if summary.is_some() && run_id.is_some() {
            Some(
                sqlx::query_scalar::<_, i64>(
                    "SELECT COALESCE(MAX(id),0) FROM task_completions WHERE task_id=?",
                )
                .bind(id)
                .fetch_one(&mut **tx)
                .await?,
            )
        } else {
            None
        };
        sqlx::query(
            "UPDATE agent_tasks SET status = ?, current_turn_id = NULL,suspend_reason=NULL,
             last_stop_reason=CASE WHEN ?='done' THEN ? ELSE COALESCE(?,last_stop_reason) END,
             finished_at = datetime('now'), updated_at = datetime('now') WHERE id = ?",
        )
        .bind(status.as_str())
        .bind(status.as_str())
        .bind(reason)
        .bind(reason)
        .bind(id)
        .execute(&mut **tx)
        .await?;
        if let Some(run) = run_id {
            sqlx::query("UPDATE turn_checkpoints SET status=?,updated_at=datetime('now') WHERE run_id=? AND status='open'")
                .bind(if status==TaskStatus::Done {"done"} else {"abandoned"})
                .bind(run).execute(&mut **tx).await?;
            sqlx::query(
                "UPDATE task_dispatch SET state='finished',finished_at=datetime('now')
                 WHERE task_id=? AND state='interrupted' AND turn_id=(
                     SELECT COALESCE(turn_id,id) FROM task_runs WHERE id=? AND task_id=task_dispatch.task_id)"
            ).bind(id).bind(run).execute(&mut **tx).await?;
        }
        if let (Some(summary), Some(previous), Some(run)) = (summary, previous_completion, run_id) {
            sqlx::query(
                "UPDATE task_completions SET summary=? WHERE task_id=? AND run_id=? AND id>?",
            )
            .bind(summary)
            .bind(id)
            .bind(run)
            .bind(previous)
            .execute(&mut **tx)
            .await?;
            sqlx::query("UPDATE chat_log SET content=content||char(10)||char(10)||?
                WHERE session_id='jeeves-main' AND source='task_completion' AND task_id=?
                AND notice_key IN (SELECT CAST(id AS TEXT) FROM task_completions WHERE task_id=? AND run_id=? AND id>?)")
                .bind(summary).bind(id).bind(id).bind(run).bind(previous).execute(&mut **tx).await?;
        }
        Ok(())
    }

    /// A human pressed pause: the reason is kept and shown, never dropped.
    pub async fn suspend(&self, id: &str, reason: Option<&str>) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("INSERT INTO task_pause_fences(task_id) SELECT id FROM agent_tasks WHERE id=? ON CONFLICT(task_id) DO UPDATE SET paused_at=datetime('now')")
            .bind(id).execute(&mut *tx).await?;
        let changed=sqlx::query("UPDATE agent_tasks SET status='suspended',suspend_reason=?,last_stop_reason=?,updated_at=datetime('now') WHERE id=? AND status IN ('pending','running','suspended','needs_attention')")
            .bind(reason).bind(reason).bind(id).execute(&mut *tx).await?.rows_affected();
        anyhow::ensure!(changed == 1, "Task has ended or is unavailable for pause");
        sqlx::query(
            "UPDATE task_job_waits SET state='cancelled' WHERE task_id=? AND state='waiting'",
        )
        .bind(id)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE task_input_waits SET state='cancelled' WHERE task_id=? AND state='waiting'",
        )
        .bind(id)
        .execute(&mut *tx)
        .await?;
        sqlx::query("UPDATE turn_checkpoints SET status='suspended',updated_at=datetime('now') WHERE status IN ('open','suspended','waiting_jobs','waiting_input') AND (run_id=(SELECT id FROM task_runs WHERE task_id=? ORDER BY started_at DESC,rowid DESC LIMIT 1) OR (run_id IS NULL AND turn_id=(SELECT current_turn_id FROM agent_tasks WHERE id=?)))")
            .bind(id).bind(id).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Something a machine must not decide alone: stopped, but still open for a human.
    /// Distinct from `suspend` so the card can show it in warning colours and say why.
    pub async fn needs_attention(&self, id: &str, reason: &str) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "UPDATE agent_tasks SET status = 'needs_attention', current_turn_id = NULL,
             suspend_reason = ?, last_stop_reason = ?, updated_at = datetime('now') WHERE id = ?",
        )
        .bind(reason)
        .bind(reason)
        .bind(id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Why it stopped, without changing the status (used after a normal terminal write).
    pub async fn set_last_stop(&self, id: &str, reason: &str) -> Result<()> {
        sqlx::query("UPDATE agent_tasks SET last_stop_reason = ? WHERE id = ?")
            .bind(reason)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// A human pressed continue: back to running; the caller starts the run.
    pub async fn resume(&self, id: &str) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("DELETE FROM task_pause_fences WHERE task_id=?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "UPDATE agent_tasks SET status = 'running', suspend_reason = NULL,
             updated_at = datetime('now') WHERE id = ?",
        )
        .bind(id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Startup reconciliation: a `running` row means the process died while carrying it
    /// (a `pending` one simply never got its first run — leave it alone).
    /// Mark it suspended with the honest reason — but the run's own checkpoint decides
    /// whether it actually continues (an `open` checkpoint resumes and flips it back).
    pub async fn reconcile_restart(&self) -> Result<Vec<TaskRow>> {
        let rows = sqlx::query_as::<_,TaskRow>(&format!(
            "UPDATE agent_tasks SET status='suspended',
                suspend_reason='the process restarted; an unfinished turn resumes automatically if it can',
                last_stop_reason='the process restarted; an unfinished turn resumes automatically if it can',
                updated_at=datetime('now')
             WHERE status='running' AND NOT EXISTS(SELECT 1 FROM trigger_executions e WHERE e.kind='cron' AND e.wake_key=agent_tasks.current_turn_id)
             AND NOT EXISTS(SELECT 1 FROM active_document_runs d WHERE d.task_id=agent_tasks.id) AND NOT EXISTS(SELECT 1 FROM personal_ops_responsibility_predecessors w WHERE w.task_id=agent_tasks.id)
             RETURNING {COLS}"))
            .fetch_all(&self.pool).await?;
        Ok(rows)
    }
}

pub async fn unintegrated_child(pool: &SqlitePool, parent: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar(
        "SELECT id FROM agent_tasks WHERE parent_task_id=? AND integrated_commit IS NULL LIMIT 1",
    )
    .bind(parent)
    .fetch_optional(pool)
    .await
}

pub async fn record_integration(
    conn: &mut sqlx::SqliteConnection,
    child: &str,
    commit: &str,
) -> sqlx::Result<bool> {
    Ok(sqlx::query(
        "UPDATE agent_tasks SET integrated_commit=? WHERE id=? AND integrated_commit IS NOT ?",
    )
    .bind(commit)
    .bind(child)
    .bind(commit)
    .execute(conn)
    .await?
    .rows_affected()
        != 0)
}

pub async fn active_task_for_run(
    pool: &SqlitePool,
    run: &str,
    session: &str,
) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT r.task_id FROM task_runs r JOIN agent_tasks t ON t.id=r.task_id WHERE r.id=? AND r.session_id=? AND t.status='running'")
        .bind(run).bind(session).fetch_optional(pool).await
}
