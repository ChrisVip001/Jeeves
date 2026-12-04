//! Strategy metadata on the same task, run, checkpoint and operation ledgers used by Runtime.
use crate::{Events, RunStatus, Runs, TaskStatus, Tasks, tasks::NewTask};
use anyhow::{Context, Result, ensure};
use jeeves_kernel::{
    domain::{
        CheckpointEnvelope, Observation, Operation, StepKind, StrategyKind, Task, TriggerSpec,
    },
    lifecycle::TaskExecutor,
    strategy::{ApprovalRequest, RunBinding},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{Sqlite, SqlitePool, Transaction};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Gate {
    Approval(ApprovalRequest),
    Approved(ApprovalRequest),
    Intent {
        operation: Operation,
        next: CheckpointEnvelope,
    },
    External {
        trigger: TriggerSpec,
        reason: String,
    },
    Signaled(Value),
    Paused(String),
    Attention(String),
}

#[derive(Debug)]
pub struct Position {
    pub run: String,
    pub task: String,
    pub title: String,
    pub task_status: TaskStatus,
    pub reason: Option<String>,
    pub binding: RunBinding,
    pub remaining: jeeves_kernel::domain::Budget,
    pub checkpoint: Option<CheckpointEnvelope>,
    pub gate: Option<Gate>,
}

#[derive(sqlx::FromRow)]
struct Record {
    run: String,
    task: String,
    title: String,
    task_status: String,
    reason: Option<String>,
    binding: String,
    budget_json: String,
    elapsed_ms: i64,
    spent_tokens: i64,
    spent_tools: i64,
    checkpoint: Option<String>,
    gate: String,
}

pub async fn load(pool: &SqlitePool, run: &str) -> Result<Position> {
    let r: Record = sqlx::query_as(
        "SELECT r.id run,t.id task,t.title,t.status task_status,r.stop_reason reason,
                s.binding,s.gate,c.messages_json checkpoint,t.budget_json,t.spent_tokens,t.spent_tools,
                MAX(0,CAST(unixepoch('subsec')*1000 AS INTEGER)-s.admitted_ms) elapsed_ms
         FROM strategy_control s JOIN task_runs r ON r.id=s.run_id JOIN agent_tasks t ON t.id=r.task_id
         LEFT JOIN turn_checkpoints c ON c.turn_id=r.id AND c.run_id=r.id WHERE r.id=?",
    )
    .bind(run).fetch_optional(pool).await?.context("Unknown strategy run")?;
    let mut remaining: jeeves_kernel::domain::Budget = serde_json::from_str(&r.budget_json)?;
    for (cap, spent) in [
        (&mut remaining.wall_ms, r.elapsed_ms),
        (&mut remaining.tokens, r.spent_tokens),
        (&mut remaining.tools, r.spent_tools),
    ] {
        if let Some(value) = cap {
            *value = value.saturating_sub(spent);
        }
    }
    Ok(Position {
        remaining,
        run: r.run,
        task: r.task,
        title: r.title,
        task_status: TaskStatus::try_from(r.task_status).map_err(anyhow::Error::msg)?,
        reason: r.reason,
        binding: serde_json::from_str(&r.binding)?,
        checkpoint: r
            .checkpoint
            .map(|cp| serde_json::from_str(&cp))
            .transpose()?,
        gate: serde_json::from_str(&r.gate)?,
    })
}

pub async fn admit(pool: &SqlitePool, task: &Task, run: &str, binding: &RunBinding) -> Result<()> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let budget = serde_json::to_string(&task.budget)?;
    Tasks::insert(
        &mut tx,
        NewTask {
            id: &task.id,
            session_id: task.conversation.as_ref().map(|c| c.session_id.as_str()),
            title: &task.title,
            goal_condition: task.goal_condition.as_deref(),
            goal_draft: None,
            acceptance_json: "[]",
            budget_json: &budget,
            cwd: task.cwd.as_deref(),
            max_rounds: 8,
            tier: None,
        },
        None,
    )
    .await?;
    crate::admission::TaskRunAdmission {
        task_id: &task.id,
        session_id: task
            .conversation
            .as_ref()
            .map_or(binding.owner.as_str(), |c| &c.session_id),
        turn_id: run,
        run_id: run,
        expected_status: TaskStatus::Pending,
        lease_owner: None,
        notify_requested: false,
        notify_target: None,
    }
    .admit_strategy_on(
        &mut tx,
        executor(binding.strategy),
        binding.strategy.as_str(),
    )
    .await?;
    sqlx::query("INSERT INTO strategy_control(run_id,binding,admitted_ms) VALUES (?,?,CAST(unixepoch('subsec')*1000 AS INTEGER))")
        .bind(run)
        .bind(serde_json::to_string(binding)?)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

fn executor(strategy: StrategyKind) -> TaskExecutor {
    match strategy {
        StrategyKind::Hybrid => TaskExecutor::Hybrid,
        StrategyKind::Workflow => TaskExecutor::Workflow,
        _ => TaskExecutor::React,
    }
}

pub async fn observations(pool: &SqlitePool, run: &str) -> Result<Vec<Observation>> {
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT strategy_observation FROM tool_operations WHERE run_id=? AND strategy_observation IS NOT NULL ORDER BY rowid",
    ).bind(run).fetch_all(pool).await?;
    rows.into_iter()
        .map(|json| Ok(serde_json::from_str(&json)?))
        .collect()
}

/// Update checkpoint, gate and public task/run projection in the caller's transaction.
async fn update_on(
    tx: &mut Transaction<'_, Sqlite>,
    position: &Position,
    checkpoint: Option<&CheckpointEnvelope>,
    gate: Option<&Gate>,
) -> Result<()> {
    if let Some(cp) = checkpoint {
        let status = if gate.is_some() { "suspended" } else { "open" };
        sqlx::query(
            "INSERT INTO turn_checkpoints(turn_id,session_id,user_message,messages_json,status,run_id,step_seq)
             VALUES(?,?,'',?,?,?,?) ON CONFLICT(turn_id) DO UPDATE SET
             messages_json=excluded.messages_json,status=excluded.status,step_seq=excluded.step_seq,updated_at=datetime('now')",
        ).bind(&position.run).bind(&position.binding.owner).bind(serde_json::to_string(cp)?)
            .bind(status).bind(&position.run).bind(cp.step_seq).execute(&mut **tx).await?;
    }
    sqlx::query("UPDATE strategy_control SET gate=? WHERE run_id=?")
        .bind(serde_json::to_string(&gate)?)
        .bind(&position.run)
        .execute(&mut **tx)
        .await?;
    let (status, reason) = match gate {
        Some(Gate::Approval(req)) => (TaskStatus::Suspended, Some(req.reason.as_str())),
        Some(Gate::External { reason, .. } | Gate::Paused(reason)) => {
            (TaskStatus::Suspended, Some(reason.as_str()))
        }
        Some(Gate::Attention(reason)) => (TaskStatus::NeedsAttention, Some(reason.as_str())),
        Some(Gate::Intent { .. }) => (
            TaskStatus::NeedsAttention,
            Some("Awaiting a confirmed operation outcome"),
        ),
        _ => (TaskStatus::Running, None),
    };
    if status == TaskStatus::Running {
        sqlx::query("UPDATE task_runs SET status='running',ended_at=NULL,stop_reason=NULL WHERE id=? AND status IN ('running','waiting','suspended')")
            .bind(&position.run).execute(&mut **tx).await?;
    } else {
        Runs::close_on(tx, &position.run, RunStatus::Waiting, reason).await?;
    }
    let changed = sqlx::query(
        "UPDATE agent_tasks SET status=?,suspend_reason=?,updated_at=datetime('now') WHERE id=? AND current_turn_id=? AND status IN ('pending','running','suspended','needs_attention')",
    ).bind(status.as_str()).bind(reason).bind(&position.task).bind(&position.run).execute(&mut **tx).await?;
    ensure!(
        changed.rows_affected() == 1,
        "Strategy does not own an open task"
    );
    Ok(())
}

pub async fn update(
    pool: &SqlitePool,
    position: &Position,
    cp: Option<&CheckpointEnvelope>,
    gate: Option<&Gate>,
    event: &str,
) -> Result<()> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    update_on(&mut tx, position, cp, gate).await?;
    Events::append_on(&mut tx, &position.task, Some(&position.run), event, None).await?;
    tx.commit().await?;
    Ok(())
}

pub async fn stage(
    pool: &SqlitePool,
    position: &Position,
    operation: &Operation,
    next: &CheckpointEnvelope,
    kind: StepKind,
    tool_reservation: u32,
) -> Result<()> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    crate::operations::require_settled(&mut tx, &position.run).await?;
    sqlx::query(
        "INSERT INTO tool_operations(id,task_id,run_id,turn_id,session_id,round_id,execution_key,tool_use_id,tool,input_json,input_digest)
         VALUES(?,?,?,?,?,?,?,?,?,?,?)",
    ).bind(&operation.id).bind(&position.task).bind(&position.run).bind(&position.run)
     .bind(&position.binding.owner).bind(operation.step_seq.to_string()).bind(&operation.execution_key)
     .bind(&operation.id).bind(&operation.tool).bind(operation.input.to_string()).bind(&operation.input_digest)
     .execute(&mut *tx).await?;
    let kind = match kind {
        StepKind::Reasoning => "reasoning",
        StepKind::Planning => "plan",
        StepKind::WorkflowNode => "workflow_node",
        StepKind::ToolDispatch => "tool",
        StepKind::Verification => "verification",
        StepKind::Synthesis => "synthesis",
    };
    sqlx::query("INSERT INTO task_steps(task_id,run_id,seq,kind,tool,input_json,idempotency_key) VALUES(?,?,?,?,?,?,?)")
        .bind(&position.task).bind(&position.run).bind(operation.step_seq).bind(kind)
        .bind(&operation.tool).bind(operation.input.to_string()).bind(&operation.id).execute(&mut *tx).await?;
    sqlx::query("UPDATE agent_tasks SET spent_tools=spent_tools+? WHERE id=?")
        .bind(1 + i64::from(tool_reservation))
        .bind(&position.task)
        .execute(&mut *tx)
        .await?;
    update_on(
        &mut tx,
        position,
        position.checkpoint.as_ref(),
        Some(&Gate::Intent {
            operation: operation.clone(),
            next: next.clone(),
        }),
    )
    .await?;
    Events::append_on(
        &mut tx,
        &position.task,
        Some(&position.run),
        "operation_started",
        Some(&operation.id),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn observed(
    pool: &SqlitePool,
    position: &Position,
    next: &CheckpointEnvelope,
    observation: &Observation,
    reconciliation: Option<&str>,
    unused_tools: u32,
) -> Result<()> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    if unused_tools > 0 {
        sqlx::query("UPDATE agent_tasks SET spent_tools=spent_tools-? WHERE id=?")
            .bind(i64::from(unused_tools))
            .bind(&position.task)
            .execute(&mut *tx)
            .await?;
    }
    let status = match (reconciliation.is_some(), observation.success) {
        (true, true) => "reconciled_success",
        (true, false) => "reconciled_failure",
        (false, true) => "succeeded",
        (false, false) => "failed",
    };
    let r = sqlx::query(
        "UPDATE tool_operations SET status=?,strategy_observation=?,output_digest=?,evidence=?,output_preview=?,settled_at=datetime('now')
         WHERE id=? AND run_id=? AND status='intent'",
    ).bind(status).bind(serde_json::to_string(observation)?).bind(&observation.output_digest)
     .bind(reconciliation).bind(&observation.summary).bind(&observation.operation_id).bind(&position.run)
     .execute(&mut *tx).await?;
    ensure!(
        r.rows_affected() == 1,
        "Operation has no unsettled intent for this run"
    );
    sqlx::query("UPDATE task_steps SET status=?,output_digest=?,note=?,ended_at=datetime('now') WHERE run_id=? AND idempotency_key=?")
        .bind(if observation.success { "ok" } else { "failed" })
        .bind(&observation.output_digest).bind(&observation.summary).bind(&position.run)
        .bind(&observation.operation_id).execute(&mut *tx).await?;
    for a in &observation.artifacts {
        sqlx::query("INSERT INTO task_artifacts(task_id,run_id,path,bytes) VALUES(?,?,?,?)
                     ON CONFLICT(run_id,path) DO UPDATE SET bytes=excluded.bytes,at=datetime('now')")
            .bind(&position.task).bind(&position.run).bind(&a.path).bind(a.bytes).execute(&mut *tx).await?;
    }
    sqlx::query("UPDATE task_runs SET tools_ok=tools_ok+?,tools_failed=tools_failed+? WHERE id=?")
        .bind(i64::from(observation.success))
        .bind(i64::from(!observation.success))
        .bind(&position.run)
        .execute(&mut *tx)
        .await?;
    update_on(&mut tx, position, Some(next), None).await?;
    Events::append_on(
        &mut tx,
        &position.task,
        Some(&position.run),
        "operation_observed",
        Some(&observation.operation_id),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn finish(
    pool: &SqlitePool,
    position: &Position,
    cp: Option<&CheckpointEnvelope>,
    status: TaskStatus,
    summary: &str,
    verdict: Option<&str>,
) -> Result<()> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    update_on(&mut tx, position, cp, None).await?;
    if let Some(verdict) = verdict {
        Events::append_on(
            &mut tx,
            &position.task,
            Some(&position.run),
            "strategy_verified",
            Some(verdict),
        )
        .await?;
    }
    Tasks::finish_run_on(
        &mut tx,
        &position.task,
        status,
        Some(summary),
        Some(&position.run),
        Some(summary),
    )
    .await?;
    sqlx::query("UPDATE turn_checkpoints SET status=? WHERE run_id=?")
        .bind(if status == TaskStatus::Done {
            "done"
        } else {
            "abandoned"
        })
        .bind(&position.run)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}
