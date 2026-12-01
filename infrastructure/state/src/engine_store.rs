//! Persistence for the standalone `RuntimeEngine`: agent definitions and instances, the task
//! lifecycle columns it drives, its checkpoint envelope and its operation intents.
use anyhow::Result;
use sqlx::SqlitePool;

pub async fn upsert_definition(
    pool: &SqlitePool,
    id: &str,
    name: &str,
    strategy: &str,
    packs_json: &str,
    policy_profile: &str,
    system_prompt: &str,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO agent_definitions (id, name, strategy, capability_packs_json, policy_profile, system_prompt)
         VALUES (?, ?, ?, ?, ?, ?)
         ON CONFLICT(id) DO UPDATE SET
             name = excluded.name,
             strategy = excluded.strategy,
             capability_packs_json = excluded.capability_packs_json,
             policy_profile = excluded.policy_profile,
             system_prompt = excluded.system_prompt",
    )
    .bind(id)
    .bind(name)
    .bind(strategy)
    .bind(packs_json)
    .bind(policy_profile)
    .bind(system_prompt)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn upsert_instance(
    pool: &SqlitePool,
    id: &str,
    definition_id: &str,
    tenant_id: &str,
    workspace_root: Option<&str>,
    status: &str,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO agent_instances (id, definition_id, tenant_id, workspace_root, status)
         VALUES (?, ?, ?, ?, ?)
         ON CONFLICT(id) DO UPDATE SET
             definition_id = excluded.definition_id,
             tenant_id = excluded.tenant_id,
             workspace_root = excluded.workspace_root,
             status = excluded.status",
    )
    .bind(id)
    .bind(definition_id)
    .bind(tenant_id)
    .bind(workspace_root)
    .bind(status)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn link_task_agent(
    pool: &SqlitePool,
    task_id: &str,
    definition_id: Option<&str>,
    instance_id: Option<&str>,
) -> Result<()> {
    sqlx::query(
        "UPDATE agent_tasks SET agent_definition_id = ?, agent_instance_id = ? WHERE id = ?",
    )
    .bind(definition_id)
    .bind(instance_id)
    .bind(task_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Operations of a run whose outcome is still unknown.
pub async fn unresolved_intents(pool: &SqlitePool, run_id: &str) -> Result<i64> {
    Ok(sqlx::query_scalar(
        "SELECT COUNT(*) FROM tool_operations WHERE run_id = ? AND status = 'intent'",
    )
    .bind(run_id)
    .fetch_one(pool)
    .await?)
}

pub async fn task_running(pool: &SqlitePool, task_id: &str, turn_id: &str) -> Result<()> {
    sqlx::query("UPDATE agent_tasks SET status = 'running', current_turn_id = ?, updated_at = datetime('now') WHERE id = ?")
        .bind(turn_id)
        .bind(task_id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn task_suspended(pool: &SqlitePool, task_id: &str, reason: &str) -> Result<()> {
    sqlx::query("UPDATE agent_tasks SET status = 'suspended', suspend_reason = ?, updated_at = datetime('now') WHERE id = ?")
        .bind(reason)
        .bind(task_id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn task_needs_attention(pool: &SqlitePool, task_id: &str, reason: &str) -> Result<()> {
    sqlx::query("UPDATE agent_tasks SET status = 'needs_attention', last_stop_reason = ?, updated_at = datetime('now') WHERE id = ?")
        .bind(reason)
        .bind(task_id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn task_done(pool: &SqlitePool, task_id: &str, summary: &str) -> Result<()> {
    sqlx::query("UPDATE agent_tasks SET status = 'done', last_stop_reason = ?, finished_at = datetime('now'), updated_at = datetime('now') WHERE id = ?")
        .bind(summary)
        .bind(task_id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn task_failed(pool: &SqlitePool, task_id: &str, reason: &str) -> Result<()> {
    sqlx::query("UPDATE agent_tasks SET status = 'failed', last_stop_reason = ?, finished_at = datetime('now'), updated_at = datetime('now') WHERE id = ?")
        .bind(reason)
        .bind(task_id)
        .execute(pool)
        .await?;
    Ok(())
}

/// The engine checkpoint envelope for a run, as stored JSON.
pub async fn load_envelope(pool: &SqlitePool, run_id: &str) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "SELECT messages_json FROM turn_checkpoints WHERE turn_id = ? AND run_id = ?",
    )
    .bind(run_id)
    .bind(run_id)
    .fetch_optional(pool)
    .await?)
}

pub async fn save_envelope(
    pool: &SqlitePool,
    run_id: &str,
    json: &str,
    iterations: i32,
    status: &str,
    step_seq: i32,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO turn_checkpoints (turn_id, session_id, user_message, messages_json, iterations, status, run_id, step_seq, updated_at)
         VALUES (?, 'engine', '', ?, ?, ?, ?, ?, datetime('now'))
         ON CONFLICT(turn_id) DO UPDATE SET
             messages_json = excluded.messages_json,
             iterations = excluded.iterations,
             status = excluded.status,
             step_seq = excluded.step_seq,
             updated_at = datetime('now')",
    )
    .bind(run_id)
    .bind(json)
    .bind(iterations)
    .bind(status)
    .bind(run_id)
    .bind(step_seq)
    .execute(pool)
    .await?;
    Ok(())
}

/// What the engine records before it executes an operation.
pub struct OperationIntent<'a> {
    pub id: &'a str,
    pub task_id: &'a str,
    pub run_id: &'a str,
    pub session_id: &'a str,
    pub execution_key: &'a str,
    pub tool: &'a str,
    pub input_json: &'a str,
    pub input_digest: &'a str,
}

pub async fn record_intent(pool: &SqlitePool, op: &OperationIntent<'_>) -> Result<()> {
    sqlx::query(
        "INSERT INTO tool_operations
            (id, task_id, run_id, turn_id, session_id, round_id, execution_key, tool_use_id, tool, input_json, input_digest, origin, status)
         VALUES (?, ?, ?, ?, ?, 'r1', ?, ?, ?, ?, ?, 'checkpoint', 'intent')
         ON CONFLICT(id) DO NOTHING",
    )
    .bind(op.id)
    .bind(op.task_id)
    .bind(op.run_id)
    .bind(op.run_id)
    .bind(op.session_id)
    .bind(op.execution_key)
    .bind(op.execution_key)
    .bind(op.tool)
    .bind(op.input_json)
    .bind(op.input_digest)
    .execute(pool)
    .await?;
    Ok(())
}

/// Settle an operation that is still an intent; a settled one is left alone.
pub async fn settle_intent(
    pool: &SqlitePool,
    id: &str,
    succeeded: bool,
    output_digest: Option<&str>,
    summary: &str,
) -> Result<()> {
    sqlx::query(
        "UPDATE tool_operations
         SET status = ?, output_digest = ?, output_preview = ?, evidence = ?, settled_at = datetime('now')
         WHERE id = ? AND status = 'intent'",
    )
    .bind(if succeeded { "succeeded" } else { "failed" })
    .bind(output_digest)
    .bind(summary)
    .bind(summary)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}
