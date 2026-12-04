//! Transactional admission of a new task execution.
use crate::{Events, TaskStatus};
use anyhow::{Result, ensure};
use jeeves_kernel::lifecycle::TaskExecutor;
use sqlx::{SqliteConnection, SqlitePool};

pub struct TaskRunAdmission<'a> {
    pub task_id: &'a str,
    pub session_id: &'a str,
    pub turn_id: &'a str,
    pub run_id: &'a str,
    pub expected_status: TaskStatus,
    pub lease_owner: Option<&'a str>,
    pub notify_requested: bool,
    pub notify_target: Option<&'a str>,
}

impl TaskRunAdmission<'_> {
    pub async fn admit_on(
        &self,
        conn: &mut SqliteConnection,
        executor: TaskExecutor,
    ) -> Result<()> {
        self.admit_impl(conn, executor, "react", false).await
    }

    pub(crate) async fn admit_strategy_on(
        &self,
        conn: &mut SqliteConnection,
        executor: TaskExecutor,
        strategy: &str,
    ) -> Result<()> {
        self.admit_impl(conn, executor, strategy, true).await
    }

    async fn admit_impl(
        &self,
        conn: &mut SqliteConnection,
        executor: TaskExecutor,
        strategy: &str,
        session_optional: bool,
    ) -> Result<()> {
        ensure!(self.expected_status.is_open(), "Task is no longer open");
        let updated = sqlx::query(
            "UPDATE agent_tasks SET status='running', current_turn_id=?, suspend_reason=NULL,
                    completion_notify_requested=?, completion_notify_target=?, updated_at=datetime('now')
             WHERE id=? AND status=? AND current_turn_id IS NULL
             AND NOT EXISTS (SELECT 1 FROM active_document_runs WHERE task_id=agent_tasks.id)
             AND NOT EXISTS (SELECT 1 FROM task_pause_fences WHERE task_id=agent_tasks.id)
             AND CASE WHEN ? IS NOT NULL THEN status='pending' AND EXISTS (
                 SELECT 1 FROM task_dispatch d JOIN task_leases l ON l.task_id=d.task_id
                 WHERE d.task_id=agent_tasks.id AND d.session_id=? AND d.turn_id=?
                   AND d.state='claimed' AND l.owner=? AND l.expires_at>=unixepoch()
             ) ELSE (session_id=? OR (session_id IS NULL AND ?)) AND NOT EXISTS (
                 SELECT 1 FROM task_dispatch WHERE task_id=agent_tasks.id
             ) END",
        )
        .bind(self.turn_id)
        .bind(self.notify_requested)
        .bind(self.notify_target)
        .bind(self.task_id)
        .bind(self.expected_status.as_str())
        .bind(self.lease_owner)
        .bind(self.session_id)
        .bind(self.turn_id)
        .bind(self.lease_owner)
        .bind(self.session_id)
        .bind(session_optional)
        .execute(&mut *conn)
        .await?;
        ensure!(
            updated.rows_affected() == 1,
            "Task admission changed before execution"
        );
        sqlx::query(
            "INSERT INTO task_runs(id,task_id,session_id,turn_id,executor,strategy) VALUES(?,?,?,?,?,?)",
        )
        .bind(self.run_id)
        .bind(self.task_id)
        .bind(self.session_id)
        .bind(self.turn_id)
        .bind(executor.as_str())
        .bind(strategy)
        .execute(&mut *conn)
        .await?;
        Events::append_on(conn, self.task_id, Some(self.run_id), "run_started", None).await?;
        Ok(())
    }

    pub async fn commit(
        &self,
        pool: &SqlitePool,
        assignment: &str,
        start_input_json: &str,
    ) -> Result<()> {
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        self.commit_on(&mut tx, assignment, start_input_json)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn commit_on(
        &self,
        conn: &mut SqliteConnection,
        assignment: &str,
        start_input_json: &str,
    ) -> Result<()> {
        self.admit_on(conn, TaskExecutor::React).await?;
        sqlx::query(
            "INSERT INTO turn_checkpoints(turn_id,session_id,run_id,user_message,messages_json,start_input_json)
             VALUES(?,?,?,?,'[]',?)"
        )
        .bind(self.turn_id)
        .bind(self.session_id)
        .bind(self.run_id)
        .bind(assignment)
        .bind(start_input_json)
        .execute(&mut *conn)
        .await?;
        Ok(())
    }
}

/// Reacquire the same task and run after recovery has checked the surviving strategy boundary.
pub async fn resume(
    pool: &SqlitePool,
    task: &str,
    run: &str,
    turn: &str,
    session: &str,
) -> Result<()> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    crate::operations::require_settled(&mut tx, run).await?;
    let changed = sqlx::query(
        "UPDATE task_runs SET status='running',ended_at=NULL,stop_reason=NULL
         WHERE id=? AND task_id=? AND executor='react' AND (turn_id=? OR (turn_id IS NULL AND id=?))
           AND (session_id IS NULL OR session_id=?) AND status IN ('running','waiting','suspended')
           AND id=(SELECT id FROM task_runs WHERE task_id=? ORDER BY started_at DESC,rowid DESC LIMIT 1)
           AND EXISTS(SELECT 1 FROM turn_checkpoints WHERE run_id=? AND turn_id=? AND session_id=? AND status='open')"
    ).bind(run).bind(task).bind(turn).bind(turn).bind(session).bind(task)
    .bind(run).bind(turn).bind(session).execute(&mut *tx).await?;
    ensure!(
        changed.rows_affected() == 1,
        "Checkpoint cannot reopen this run"
    );
    let changed = sqlx::query(
        "UPDATE agent_tasks SET status='running', current_turn_id=?, suspend_reason=NULL,updated_at=datetime('now')
         WHERE id=? AND status IN ('pending','running','suspended','needs_attention')
           AND (current_turn_id IS NULL OR current_turn_id=?)
           AND NOT EXISTS(SELECT 1 FROM task_pause_fences WHERE task_id=agent_tasks.id)"
    ).bind(turn).bind(task).bind(turn).execute(&mut *tx).await?;
    ensure!(
        changed.rows_affected() == 1,
        "Recovered task is paused or unavailable"
    );
    tx.commit().await?;
    Ok(())
}
