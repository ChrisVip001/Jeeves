//! Workbench document proposals still awaiting a human decision.
use sqlx::SqlitePool;

pub async fn approval_row(
    pool: &SqlitePool,
    task: &str,
    turn: &str,
    revision: i64,
) -> sqlx::Result<Option<(i32, i64, Option<String>)>> {
    sqlx::query_as("SELECT p.revision,d.offered_at,t.goal_condition FROM workbench_documents d JOIN agent_tasks t ON t.id=d.task_id
         JOIN session_permissions p ON p.session_id=t.session_id WHERE t.id=? AND t.status='running'
         AND t.current_turn_id=? AND d.revision=? AND d.closed=0 AND p.mode IN ('standard','fullAccess')")
        .bind(task).bind(turn).bind(revision).fetch_optional(pool).await
}

pub async fn awaiting_snapshots(pool: &SqlitePool, session: &str) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar(
        "SELECT d.checkpoint FROM workbench_documents d JOIN agent_tasks t ON t.id=d.task_id
         WHERE t.session_id=? AND t.status='running' AND d.closed=0
         AND json_extract(d.checkpoint,'$.phase')='AwaitingApproval'",
    )
    .bind(session)
    .fetch_all(pool)
    .await
}

pub async fn insert_document(
    conn: &mut sqlx::SqliteConnection,
    task: &str,
    run: &str,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO workbench_documents(task_id,version,revision,checkpoint) VALUES(?,1,0,?)",
    )
    .bind(task)
    .bind(run)
    .execute(conn)
    .await?;
    Ok(())
}

/// One document revision may only move forward while the task, turn and permission revision still
/// match what the worker was admitted with.
pub struct Revision<'a> {
    pub run: &'a str,
    pub revision: i64,
    pub awaiting: bool,
    pub approving: bool,
    pub policy: Option<i32>,
    pub task: &'a str,
    pub previous: i64,
    pub turn: &'a str,
    pub needs_permission: bool,
}

pub async fn save_revision(
    conn: &mut sqlx::SqliteConnection,
    r: &Revision<'_>,
) -> sqlx::Result<bool> {
    Ok(sqlx::query("UPDATE workbench_documents SET revision=?, checkpoint=?,
        offered_at=CASE WHEN ? THEN unixepoch() ELSE offered_at END,
        grant_policy=CASE WHEN ? THEN ? ELSE grant_policy END
     WHERE task_id=? AND revision=? AND closed=0 AND version=1
     AND EXISTS(SELECT 1 FROM agent_tasks t WHERE t.id=workbench_documents.task_id
                AND t.status='running' AND t.current_turn_id=?)
     AND (NOT ? OR EXISTS(SELECT 1 FROM session_permissions p JOIN agent_tasks t ON t.session_id=p.session_id
                WHERE t.id=workbench_documents.task_id AND p.mode IN ('standard','fullAccess')
                AND p.revision=CASE WHEN ? THEN ? ELSE grant_policy END))")
        .bind(r.revision).bind(r.run)
        .bind(r.awaiting).bind(r.approving).bind(r.policy)
        .bind(r.task).bind(r.previous).bind(r.turn)
        .bind(r.needs_permission).bind(r.approving).bind(r.policy)
        .execute(conn).await?.rows_affected() == 1)
}

pub async fn log_approval(
    conn: &mut sqlx::SqliteConnection,
    turn: &str,
    request: &str,
    destination: &str,
    outcome: &str,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO approval_log(turn_id,request_id,tool,args_preview,reason,outcome,actor)
                 VALUES(?,?,'deliver_document',?,'Workbench document review',?,'owner')",
    )
    .bind(turn)
    .bind(request)
    .bind(destination)
    .bind(outcome)
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn load(pool: &sqlx::SqlitePool, task: &str) -> sqlx::Result<Option<(i64, String)>> {
    sqlx::query_as("SELECT revision,checkpoint FROM workbench_documents WHERE task_id=? AND version=1 AND closed=0")
        .bind(task).fetch_optional(pool).await
}

pub async fn is_active(pool: &sqlx::SqlitePool, task: &str) -> sqlx::Result<bool> {
    Ok(
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM active_document_runs WHERE task_id=?)")
            .bind(task)
            .fetch_one(pool)
            .await?,
    )
}

pub async fn hold_attention(
    conn: &mut sqlx::SqliteConnection,
    task: &str,
    reason: &str,
) -> sqlx::Result<bool> {
    Ok(sqlx::query("UPDATE agent_tasks SET status='needs_attention',last_stop_reason=?,suspend_reason=?,updated_at=datetime('now')
        WHERE id=? AND status='running' AND EXISTS(SELECT 1 FROM active_document_runs d WHERE d.task_id=agent_tasks.id AND d.turn_id=agent_tasks.current_turn_id)")
        .bind(reason).bind(reason).bind(task).execute(conn).await?.rows_affected() == 1)
}

pub async fn hold_run(
    conn: &mut sqlx::SqliteConnection,
    task: &str,
    reason: &str,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE task_runs SET status='waiting',stop_reason=? WHERE id=(SELECT id FROM active_document_runs WHERE task_id=?)")
        .bind(reason).bind(task).execute(conn).await?;
    Ok(())
}

pub async fn resume_checkpoint(
    conn: &mut sqlx::SqliteConnection,
    task: &str,
    run: &str,
    revision: i64,
    previous: i64,
) -> sqlx::Result<bool> {
    Ok(sqlx::query("UPDATE workbench_documents SET checkpoint=?,revision=?,grant_policy=NULL,offered_at=unixepoch()
                    WHERE task_id=? AND revision=? AND closed=0")
        .bind(run).bind(revision).bind(task).bind(previous)
        .execute(conn).await?.rows_affected() == 1)
}

pub async fn resume_task(
    conn: &mut sqlx::SqliteConnection,
    task: &str,
    turn: &str,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE agent_tasks SET status='running',current_turn_id=?,last_stop_reason=NULL,suspend_reason=NULL,updated_at=datetime('now') WHERE id=?")
        .bind(turn).bind(task).execute(conn).await?;
    Ok(())
}

pub async fn resume_run(
    conn: &mut sqlx::SqliteConnection,
    task: &str,
    run: &str,
) -> sqlx::Result<bool> {
    Ok(sqlx::query("UPDATE task_runs SET status='running',stop_reason=NULL WHERE id=(SELECT id FROM active_document_runs WHERE task_id=?) AND id=?")
        .bind(task).bind(run).execute(conn).await?.rows_affected() == 1)
}

pub async fn clear_pause_fences(conn: &mut sqlx::SqliteConnection, task: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM task_pause_fences WHERE task_id=?")
        .bind(task)
        .execute(conn)
        .await?;
    Ok(())
}

pub async fn stale_grant(
    conn: &mut sqlx::SqliteConnection,
    task: &str,
    run: &str,
    revision: i64,
    previous: i64,
) -> sqlx::Result<bool> {
    Ok(sqlx::query("UPDATE workbench_documents SET revision=?, checkpoint=?, grant_policy=NULL, offered_at=unixepoch()
            WHERE task_id=? AND revision=? AND closed=0")
        .bind(revision).bind(run).bind(task).bind(previous)
        .execute(conn).await?.rows_affected() == 1)
}

pub async fn close_document(
    conn: &mut sqlx::SqliteConnection,
    task: &str,
    revision: i64,
) -> sqlx::Result<bool> {
    Ok(sqlx::query(
        "UPDATE workbench_documents SET closed=1 WHERE task_id=? AND revision=? AND closed=0",
    )
    .bind(task)
    .bind(revision)
    .execute(conn)
    .await?
    .rows_affected()
        == 1)
}

pub async fn set_rounds(
    conn: &mut sqlx::SqliteConnection,
    run: &str,
    rounds: i64,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE task_runs SET rounds=? WHERE id=?")
        .bind(rounds)
        .bind(run)
        .execute(conn)
        .await?;
    Ok(())
}

pub async fn set_rounds_used(
    conn: &mut sqlx::SqliteConnection,
    task: &str,
    rounds: i64,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE agent_tasks SET rounds_used=? WHERE id=?")
        .bind(rounds)
        .bind(task)
        .execute(conn)
        .await?;
    Ok(())
}
