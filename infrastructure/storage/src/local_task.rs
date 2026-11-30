//! Typed SQL for the local general-task host: admission, reruns, receipts and routes.
use sqlx::{SqliteConnection, SqlitePool};

pub type Saved = (String, String, String, Option<String>);

/// Original message, model binding, acceptance and goal of an already admitted task.
pub async fn saved_assignment(
    conn: &mut SqliteConnection,
    id: &str,
) -> sqlx::Result<Option<Saved>> {
    sqlx::query_as("SELECT c.user_message,r.binding,t.acceptance_json,t.goal_condition FROM turn_checkpoints c JOIN agent_tasks t ON t.id=c.run_id JOIN run_model_routes r ON r.run_id=c.run_id WHERE c.turn_id=?")
        .bind(id)
        .fetch_optional(conn)
        .await
}

/// Source, event key, description and expiry of the task's input condition.
pub async fn input_condition(conn: &mut SqliteConnection, id: &str) -> sqlx::Result<Option<Saved>> {
    sqlx::query_as(
        "SELECT source,event_key,description,expires_at FROM task_input_conditions WHERE task_id=?",
    )
    .bind(id)
    .fetch_optional(conn)
    .await
}

/// Stored evidence reads and bindings of a task.
pub async fn evidence_grant(
    conn: &mut SqliteConnection,
    id: &str,
) -> sqlx::Result<(Option<String>, Option<String>)> {
    sqlx::query_as("SELECT evidence_reads,evidence_bindings FROM agent_tasks WHERE id=?")
        .bind(id)
        .fetch_one(conn)
        .await
}

/// Creates a session with standard permissions.
pub async fn create_session(conn: &mut SqliteConnection, id: &str) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO sessions(id) VALUES(?)")
        .bind(id)
        .execute(&mut *conn)
        .await?;
    sqlx::query("INSERT INTO session_permissions(session_id,mode,revision) VALUES(?,'standard',1)")
        .bind(id)
        .execute(conn)
        .await?;
    Ok(())
}

/// Task that owns the run, if the run exists.
pub async fn run_owner(conn: &mut SqliteConnection, run: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT task_id FROM task_runs WHERE id=?")
        .bind(run)
        .fetch_optional(conn)
        .await
}

/// Goal and model binding recorded when the task was first admitted.
pub async fn original_assignment(
    conn: &mut SqliteConnection,
    task: &str,
) -> sqlx::Result<Option<(String, String)>> {
    sqlx::query_as("SELECT c.user_message,r.binding FROM turn_checkpoints c JOIN run_model_routes r ON r.run_id=c.run_id WHERE c.turn_id=? AND c.session_id=?")
        .bind(task)
        .bind(task)
        .fetch_optional(conn)
        .await
}

/// Returns a finished task to pending unless it is paused. True when it changed.
pub async fn reopen_done(conn: &mut SqliteConnection, task: &str) -> sqlx::Result<bool> {
    let changed = sqlx::query("UPDATE agent_tasks SET status='pending',current_turn_id=NULL,finished_at=NULL,last_stop_reason=NULL,checks_json='[]',rounds_used=0 WHERE id=? AND status='done' AND NOT EXISTS(SELECT 1 FROM task_pause_fences WHERE task_id=?)")
        .bind(task)
        .bind(task)
        .execute(conn)
        .await?;
    Ok(changed.rows_affected() == 1)
}

/// Records the model binding a run executes with.
pub async fn save_route(conn: &mut SqliteConnection, run: &str, binding: &str) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO run_model_routes(run_id,binding) VALUES(?,?)")
        .bind(run)
        .bind(binding)
        .execute(conn)
        .await?;
    Ok(())
}

/// Model binding of a run.
pub async fn route_binding(pool: &SqlitePool, run: &str) -> sqlx::Result<String> {
    sqlx::query_scalar("SELECT binding FROM run_model_routes WHERE run_id=?")
        .bind(run)
        .fetch_one(pool)
        .await
}

/// `(run_id, status)` of each completion that names a run, oldest first.
pub async fn run_receipts(pool: &SqlitePool, task: &str) -> sqlx::Result<Vec<(String, String)>> {
    sqlx::query_as("SELECT run_id,status FROM task_completions WHERE task_id=? AND run_id IS NOT NULL ORDER BY rowid")
        .bind(task)
        .fetch_all(pool)
        .await
}

/// `(status, summary)` of each completion, oldest first.
pub async fn receipts(
    pool: &SqlitePool,
    task: &str,
) -> sqlx::Result<Vec<(String, Option<String>)>> {
    sqlx::query_as("SELECT status,summary FROM task_completions WHERE task_id=? ORDER BY id")
        .bind(task)
        .fetch_all(pool)
        .await
}

/// A fresh random identifier.
pub async fn random_id(pool: &SqlitePool) -> sqlx::Result<String> {
    sqlx::query_scalar("SELECT lower(hex(randomblob(16)))")
        .fetch_one(pool)
        .await
}
