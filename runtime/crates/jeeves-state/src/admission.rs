//! Transactional admission of a new task execution.
use crate::{Events, TaskStatus};
use anyhow::{Result, ensure};
use sqlx::SqlitePool;

pub struct TaskRunAdmission<'a> {
    pub task_id: &'a str,
    pub session_id: &'a str,
    pub turn_id: &'a str,
    pub run_id: &'a str,
    pub expected_status: TaskStatus,
    pub dispatched: bool,
    pub notify_requested: bool,
    pub notify_target: Option<&'a str>,
}

impl TaskRunAdmission<'_> {
    pub async fn commit(&self, pool: &SqlitePool) -> Result<()> {
        ensure!(self.expected_status.is_open(), "Task is no longer open");
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        let updated = sqlx::query(
            "UPDATE agent_tasks SET status='running', current_turn_id=?, suspend_reason=NULL,
                    completion_notify_requested=?, completion_notify_target=?, updated_at=datetime('now')
             WHERE id=? AND status=? AND current_turn_id IS NULL
             AND NOT EXISTS (SELECT 1 FROM task_pause_fences WHERE task_id=agent_tasks.id)
             AND CASE WHEN ? THEN status='pending' AND EXISTS (
                 SELECT 1 FROM task_dispatch d JOIN task_leases l ON l.task_id=d.task_id
                 WHERE d.task_id=agent_tasks.id AND d.session_id=? AND d.turn_id=?
                   AND d.state='claimed' AND l.expires_at>=unixepoch()
             ) ELSE session_id=? AND NOT EXISTS (
                 SELECT 1 FROM task_dispatch WHERE task_id=agent_tasks.id
             ) END",
        )
        .bind(self.turn_id)
        .bind(self.notify_requested)
        .bind(self.notify_target)
        .bind(self.task_id)
        .bind(self.expected_status)
        .bind(self.dispatched)
        .bind(self.session_id)
        .bind(self.turn_id)
        .bind(self.session_id)
        .execute(&mut *tx)
        .await?;
        ensure!(
            updated.rows_affected() == 1,
            "Task admission changed before execution"
        );
        sqlx::query("INSERT INTO task_runs(id,task_id,session_id,turn_id) VALUES(?,?,?,?)")
            .bind(self.run_id)
            .bind(self.task_id)
            .bind(self.session_id)
            .bind(self.turn_id)
            .execute(&mut *tx)
            .await?;
        Events::append_on(
            &mut tx,
            self.task_id,
            Some(self.run_id),
            "run_started",
            None,
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }
}
