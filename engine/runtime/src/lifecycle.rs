//! Durable commands shared by the standalone host and the workbench.
use anyhow::{Context, Result, ensure};
use jeeves_infra::provider::Message;
use jeeves_state::{
    CheckpointRow, Checkpoints, Runs, TaskRow,
    admission::TaskRunAdmission,
    operations::{OperationOwner, Reconciliation, ToolOperations},
};
use sqlx::{SqliteConnection, SqlitePool};

/// Resolve a general checkpoint to its original execution, including legacy turn identities.
pub async fn recovery_owner(
    pool: &SqlitePool,
    cp: &CheckpointRow,
) -> Result<Option<jeeves_state::RunRow>> {
    if let Some(id) = &cp.run_id {
        let owner = Runs::new(pool.clone())
            .for_turn(&cp.turn_id)
            .await?
            .filter(|r| {
                r.id == *id
                    && r.executor == jeeves_engine::lifecycle::TaskExecutor::React
                    && r.session_id.as_ref().is_none_or(|s| s == &cp.session_id)
            })
            .context("Run ownership does not match the general checkpoint")?;
        return Ok(Some(owner));
    }
    ensure!(
        Checkpoints::new(pool.clone())
            .is_chat_turn(&cp.turn_id)
            .await?,
        "Task checkpoint is missing its execution identity; review it before continuing"
    );
    Ok(None)
}

pub async fn checkpoint(pool: &SqlitePool, task: &TaskRow) -> Result<Option<CheckpointRow>> {
    let run = Runs::new(pool.clone())
        .list_by_task(&task.id, 1)
        .await?
        .into_iter()
        .next();
    let turn_id = task.current_turn_id.as_deref().or_else(|| {
        run.as_ref()
            .map(|run| run.turn_id.as_deref().unwrap_or(&run.id))
    });
    let Some(turn_id) = turn_id else {
        return Ok(None);
    };
    let checkpoint = Checkpoints::new(pool.clone()).get(turn_id).await?;
    if let Some(checkpoint) = &checkpoint {
        let Some(run) = run.as_ref() else {
            return Err(anyhow::anyhow!("checkpoint has no task execution identity"));
        };
        if checkpoint.run_id.as_deref() != Some(run.id.as_str()) {
            return Err(anyhow::anyhow!(
                "checkpoint does not match the task's latest run"
            ));
        }
    }
    if checkpoint.is_none()
        && run.as_ref().is_some_and(|r| {
            r.executor == jeeves_engine::lifecycle::TaskExecutor::React
                && r.turn_id.is_some()
                && matches!(r.status.as_str(), "running" | "waiting" | "suspended")
        })
    {
        return Err(anyhow::anyhow!(
            "active task run has no strategy checkpoint"
        ));
    }
    Ok(checkpoint)
}

pub fn require_known_messages(messages: &[Message]) -> Result<()> {
    ensure!(
        crate::recovery::pending_tools(messages)
            .map_err(anyhow::Error::msg)?
            .is_empty(),
        "tool outcomes are unknown; reconcile their external effects before resuming"
    );
    Ok(())
}

pub fn require_known(cp: &CheckpointRow) -> Result<()> {
    require_known_messages(&serde_json::from_str::<Vec<Message>>(&cp.messages_json)?)
}

pub async fn admit_on(
    conn: &mut SqliteConnection,
    command: TaskRunAdmission<'_>,
    assignment: &str,
    input: &str,
) -> Result<()> {
    let previous: Option<(String, Option<String>, bool)> = sqlx::query_as(
        "SELECT r.id,c.messages_json,(r.executor='react' AND r.turn_id IS NOT NULL AND r.status IN ('running','waiting','suspended'))
         FROM task_runs r LEFT JOIN turn_checkpoints c ON c.run_id=r.id AND c.turn_id=coalesce(r.turn_id,r.id)
         WHERE r.task_id=? ORDER BY r.started_at DESC,r.rowid DESC LIMIT 1",
    ).bind(command.task_id).fetch_optional(&mut *conn).await?;
    if let Some((run, messages, active)) = previous {
        jeeves_state::operations::require_settled(conn, &run).await?;
        if let Some(json) = messages {
            require_known_messages(&serde_json::from_str::<Vec<Message>>(&json)?)?;
        } else {
            ensure!(!active, "Active task run has no strategy checkpoint");
        }
    }
    command.commit_on(conn, assignment, input).await
}

pub async fn admit(
    pool: &SqlitePool,
    command: TaskRunAdmission<'_>,
    assignment: &str,
    input: &str,
) -> Result<()> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    admit_on(&mut tx, command, assignment, input).await?;
    tx.commit().await?;
    Ok(())
}

pub async fn authorize_resume(
    pool: &SqlitePool,
    task: &str,
    cp: &CheckpointRow,
    expected_messages: &str,
) -> Result<()> {
    require_known(cp)?;
    jeeves_state::human_pauses::HumanPauses::new(pool.clone())
        .resume_checkpoint(task, &cp.turn_id, expected_messages, &cp.messages_json)
        .await
}

pub async fn resume(pool: &SqlitePool, task: &str, cp: &CheckpointRow) -> Result<()> {
    require_known(cp)?;
    let run = cp.run_id.as_deref().context("Missing execution identity")?;
    jeeves_state::admission::resume(pool, task, run, &cp.turn_id, &cp.session_id).await
}

pub async fn reconcile(
    pool: &SqlitePool,
    task: &str,
    operation: &str,
    digest: &str,
    resolution: &str,
    evidence: &str,
    session_active: impl FnOnce(&str) -> bool,
) -> Result<()> {
    let ledger = ToolOperations::new(pool.clone());
    let op = ledger
        .get(operation)
        .await?
        .filter(|r| r.task_id.as_deref() == Some(task))
        .context("Operation does not belong to this task")?;
    ensure!(
        !session_active(&op.session_id),
        "Pause the execution and wait for it to stop before reconciling"
    );
    let cp = Checkpoints::new(pool.clone())
        .get(&op.turn_id)
        .await?
        .context("Operation checkpoint is unavailable")?;
    let messages = crate::recovery::reconciled_messages(&cp, &op, digest, resolution, evidence)
        .map_err(anyhow::Error::msg)?;
    ledger
        .reconcile(Reconciliation {
            owner: OperationOwner::Task(task),
            operation_id: operation,
            expected_checkpoint_digest: digest,
            resolution,
            evidence,
            messages_json: &messages,
        })
        .await
}

pub async fn restore_intents(
    pool: &SqlitePool,
    task: &TaskRow,
    checkpoint: Option<&CheckpointRow>,
    active: impl FnOnce(&str) -> bool,
) -> Result<()> {
    if let Some(cp) = checkpoint
        && matches!(
            (task.status, cp.status.as_str()),
            (
                jeeves_state::TaskStatus::Suspended | jeeves_state::TaskStatus::NeedsAttention,
                "suspended"
            ) | (jeeves_state::TaskStatus::Cancelled, "abandoned")
        )
        && !active(&cp.session_id)
    {
        let messages: Vec<Message> = serde_json::from_str(&cp.messages_json)?;
        let pending = crate::recovery::pending_tools(&messages).map_err(anyhow::Error::msg)?;
        if !pending.is_empty() {
            let operations: Vec<_> = pending
                .into_iter()
                .map(
                    |(id, (tool, input))| jeeves_state::operations::OperationSnapshot {
                        position: None,
                        proposed_only: false,
                        tool_use_id: id.into(),
                        tool: tool.into(),
                        input_json: input.to_string(),
                        output: None,
                    },
                )
                .collect();
            ToolOperations::new(pool.clone())
                .recover_intents(cp, &operations)
                .await?;
        }
    }
    Ok(())
}

pub async fn check_owner(
    pool: &SqlitePool,
    row: &CheckpointRow,
    task: &str,
    expected: &str,
    device_held: bool,
) -> Result<()> {
    let cps = Checkpoints::new(pool.clone());
    let runs = Runs::new(pool.clone());
    let pause = jeeves_state::human_pauses::HumanPauses::new(pool.clone())
        .is_paused(task)
        .await?;
    if pause || device_held {
        cps.finish(&row.turn_id, "suspended").await?;
        anyhow::bail!(if pause {
            "Paused by the user; explicit continuation is required"
        } else {
            "Held while you were in control of the browser; open a fresh browser to continue"
        });
    }
    if runs
        .list_by_task(task, 1)
        .await?
        .first()
        .map(|run| run.id.as_str())
        != row.run_id.as_deref()
    {
        cps.finish(&row.turn_id, "abandoned").await?;
        if let Some(id) = &row.run_id {
            runs.supersede(id).await?;
        }
        anyhow::bail!("Checkpoint belongs to an older execution");
    }
    ensure!(
        jeeves_state::Tasks::new(pool.clone())
            .get(task)
            .await?
            .is_some_and(|t| t.status.is_open()),
        "Recovered task is no longer open"
    );
    let current = cps
        .get(&row.turn_id)
        .await?
        .context("Missing execution checkpoint")?;
    ensure!(
        current.status == expected
            && current.run_id == row.run_id
            && current.session_id == row.session_id
            && current.round_id == row.round_id
            && current.iterations == row.iterations
            && current.start_input_json == row.start_input_json
            && (row.start_input_json.is_none() || current.messages_json == row.messages_json),
        "Recovered checkpoint admission changed"
    );
    Ok(())
}

pub async fn admission_candidate(pool: &SqlitePool, id: &str, dispatched: bool) -> Result<TaskRow> {
    let task = jeeves_state::Tasks::new(pool.clone())
        .get(id)
        .await?
        .context("Task is unavailable")?;
    let queued = jeeves_state::dispatch::TaskDispatch::new(pool.clone())
        .get(id)
        .await?
        .is_some();
    ensure!(
        task.status.is_open()
            && (if dispatched {
                task.status == jeeves_state::TaskStatus::Pending
            } else {
                !queued
            }),
        "Task admission changed; inspect its current state before continuing"
    );
    if let Some(cp) = checkpoint(pool, &task).await? {
        require_known(&cp)?;
    }
    Ok(task)
}
