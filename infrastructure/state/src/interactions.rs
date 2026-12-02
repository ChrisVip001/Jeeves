//! Human-message admission and receipts. Claimed work is never automatically replayed.
use anyhow::{Result, ensure};
use sqlx::{FromRow, SqlitePool};
#[derive(FromRow)]
pub struct Receipt {
    pub input_json: String,
    pub state: String,
    pub result_json: Option<String>,
    pub events_json: Option<String>,
    pub error: Option<String>,
}
pub async fn claim(
    pool: &SqlitePool,
    session: &str,
    message: &str,
    turn: &str,
    input: &str,
) -> Result<bool> {
    Ok(sqlx::query("INSERT INTO interaction_receipts(session_id,message_id,turn_id,input_json,state) VALUES(?,?,?,?,'claimed') ON CONFLICT DO NOTHING")
        .bind(session).bind(message).bind(turn).bind(input).execute(pool).await?.rows_affected()==1)
}
pub async fn get(pool: &SqlitePool, session: &str, message: &str) -> Result<Receipt> {
    Ok(sqlx::query_as("SELECT input_json,state,result_json,events_json,error FROM interaction_receipts WHERE session_id=? AND message_id=?")
        .bind(session).bind(message).fetch_one(pool).await?)
}

pub async fn has_local_source_scope(pool: &SqlitePool, session: &str, turn: &str) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM interaction_receipts WHERE session_id=? AND turn_id=? AND json_extract(input_json,'$.localSourceScope') IS NOT NULL)",
    )
    .bind(session)
    .bind(turn)
    .fetch_one(pool)
    .await?)
}
/// The claimed message retains its start event across a process restart.
pub async fn record_start(pool: &SqlitePool, session: &str, turn: &str, event: &str) -> Result<()> {
    sqlx::query("UPDATE interaction_receipts SET events_json=json_array(json(?)) WHERE session_id=? AND turn_id=? AND state='claimed' AND events_json IS NULL")
        .bind(event).bind(session).bind(turn).execute(pool).await?;
    Ok(())
}

pub enum Origin<'a> {
    Turn,
    Resumed,
    Acknowledgement(&'a str),
}

pub struct Completion<'a> {
    pub turn: &'a str,
    pub close_checkpoint: bool,
    pub result: &'a str,
    pub event: &'a str,
    pub origin: Origin<'a>,
}

/// Transcript and replay evidence become visible together. Turns outside main chat have no claim.
pub async fn record_exchange(
    pool: &SqlitePool,
    exchange: crate::chat::Exchange<'_>,
    completion: Completion<'_>,
) -> Result<()> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let receipt: Option<(String,Option<String>)> = sqlx::query_as(
        "SELECT state,json_extract(events_json,'$[0]') FROM interaction_receipts WHERE session_id=? AND turn_id=?")
        .bind(exchange.session_id).bind(completion.turn).fetch_optional(&mut *tx).await?;
    match receipt {
        Some((state, started)) if state == "claimed" => {
            let first = match completion.origin {
                Origin::Acknowledgement(event) => Some(event),
                _ => started.as_deref(),
            }
            .ok_or_else(|| anyhow::anyhow!("Missing interaction start evidence"))?;
            sqlx::query("UPDATE interaction_receipts SET state='completed',result_json=?,events_json=json_array(json(?),json(?)) WHERE session_id=? AND turn_id=?")
                .bind(completion.result).bind(first).bind(completion.event).bind(exchange.session_id).bind(completion.turn).execute(&mut *tx).await?;
        }
        Some((state, _)) => ensure!(
            state == "completed" && matches!(completion.origin, Origin::Resumed),
            "Human message receipt is no longer claimable"
        ),
        None => ensure!(
            !matches!(completion.origin, Origin::Acknowledgement(_)),
            "Interaction has no matching admission"
        ),
    }
    if completion.close_checkpoint {
        sqlx::query("UPDATE turn_checkpoints SET status='done', updated_at=datetime('now') WHERE session_id=? AND turn_id=? AND status='open'")
            .bind(exchange.session_id).bind(completion.turn).execute(&mut *tx).await?;
    }
    exchange.append_on(&mut tx).await?;
    tx.commit().await?;
    Ok(())
}
pub async fn fail(pool: &SqlitePool, session: &str, message: &str, error: &str) -> Result<()> {
    let mut tx = pool.begin().await?;
    let turn: Option<Option<String>> = sqlx::query_scalar("UPDATE interaction_receipts SET state='failed',error=? WHERE session_id=? AND message_id=? AND state='claimed' RETURNING turn_id")
        .bind(error).bind(session).bind(message).fetch_optional(&mut *tx).await?;
    if let Some(turn) = turn.flatten() {
        sqlx::query("UPDATE turn_checkpoints SET status='suspended',updated_at=datetime('now') WHERE session_id=? AND turn_id=? AND run_id IS NULL AND status='open'")
            .bind(session).bind(turn).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// The tool intent a committed handoff answers, when one was invoked.
pub async fn operation_id(
    conn: &mut sqlx::SqliteConnection,
    session: &str,
    turn: &str,
    invocation: Option<&str>,
) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT o.id FROM tool_operations o JOIN turn_checkpoints c ON c.turn_id=o.turn_id AND c.round_id=o.round_id WHERE o.session_id=? AND o.turn_id=? AND o.status='intent' AND o.task_id IS NULL AND ?=o.round_id||':'||o.execution_key")
        .bind(session).bind(turn).bind(invocation).fetch_optional(conn).await
}

/// The most recent human-readable operation evidence for a channel message.
pub async fn recent_evidence(
    conn: &mut sqlx::SqliteConnection,
    session: &str,
    turn_prefix: &str,
) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar("SELECT o.id FROM tool_operations o JOIN (SELECT turn_id FROM ledger_turns WHERE session_id=? AND turn_id NOT LIKE ? ORDER BY rowid DESC LIMIT 2) l ON l.turn_id=o.turn_id WHERE o.session_id=? AND o.task_id IS NULL AND ((o.output_preview IS NOT NULL AND o.status IN ('succeeded','failed')) OR o.status IN ('reconciled_success','reconciled_failure')) ORDER BY o.rowid DESC LIMIT 32")
        .bind(session).bind(format!("{turn_prefix}%")).bind(session).fetch_all(conn).await
}

/// The durable part of one human-message handoff: which message it answers, what the worker was
/// told, and the evidence that made the operation admissible.
pub struct Handoff<'a> {
    pub message: &'a str,
    pub instruction: &'a str,
    pub context: &'a str,
    pub evidence_json: &'a str,
    pub operation: Option<&'a str>,
}

pub async fn insert_handoff(
    conn: &mut sqlx::SqliteConnection,
    task: &str,
    session: &str,
    handoff: &Handoff<'_>,
) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO conversation_handoffs(task_id,session_id,message_id,instruction,context,evidence_json,operation_id) VALUES(?,?,?,?,?,?,?)")
        .bind(task).bind(session).bind(handoff.message).bind(handoff.instruction)
        .bind(handoff.context).bind(handoff.evidence_json).bind(handoff.operation)
        .execute(conn).await?;
    Ok(())
}

pub async fn intent_operation(
    pool: &SqlitePool,
    turn: &str,
    round: Option<&str>,
    call: &str,
    session: &str,
    input_json: &str,
) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT id FROM tool_operations WHERE turn_id=? AND round_id=? AND tool_use_id=? AND session_id=?
         AND task_id IS NULL AND status='intent' AND input_json=?")
        .bind(turn).bind(round).bind(call).bind(session).bind(input_json)
        .fetch_optional(pool).await
}

pub async fn handoffs_for_operation(
    pool: &SqlitePool,
    operation: &str,
) -> sqlx::Result<Vec<(String, String)>> {
    sqlx::query_as(
        "SELECT task_id,instruction FROM conversation_handoffs WHERE operation_id=? ORDER BY rowid",
    )
    .bind(operation)
    .fetch_all(pool)
    .await
}

/// The tasks a claimed message committed, across handoffs and amendments.
pub async fn claimed_tasks(
    pool: &SqlitePool,
    session: &str,
    message: &str,
) -> sqlx::Result<Vec<(String, String)>> {
    sqlx::query_as("SELECT t.id,t.title FROM conversation_handoffs h JOIN agent_tasks t ON t.id=h.task_id WHERE h.session_id=? AND h.message_id=? UNION ALL SELECT t.id,t.title FROM task_amendments a JOIN agent_tasks t ON t.id=a.task_id WHERE t.session_id=? AND a.message_id=?")
        .bind(session).bind(message).bind(session).bind(message).fetch_all(pool).await
}

pub async fn started_tasks(
    pool: &SqlitePool,
    session: &str,
    turn: &str,
) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar("SELECT h.task_id FROM conversation_handoffs h JOIN interaction_receipts i ON i.session_id=h.session_id AND i.message_id=h.message_id WHERE i.session_id=? AND i.turn_id=? ORDER BY h.rowid")
        .bind(session).bind(turn).fetch_all(pool).await
}

/// The task a tool approval's turn was admitted for, when the human still owns it.
pub async fn run_task_for_turn(
    pool: &SqlitePool,
    turn: &str,
    session: &str,
    task: Option<&str>,
) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT r.task_id FROM task_runs r JOIN agent_tasks t ON t.id=r.task_id WHERE r.turn_id=? AND t.session_id=? AND (? IS NULL OR t.id=?)")
        .bind(turn).bind(session).bind(task).bind(task).fetch_optional(pool).await
}

/// Recent tasks this channel sender created, newest first.
pub async fn tasks_from_source(
    pool: &SqlitePool,
    session: &str,
    channel: &str,
    chat_id: &str,
    sender_id: &str,
) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar(
        "SELECT t.id FROM agent_tasks t JOIN task_sources s ON s.task_id = t.id
         WHERE t.session_id = ? AND s.channel = ? AND s.chat_id = ? AND s.sender_id = ?
         ORDER BY t.created_at DESC, t.id DESC LIMIT 20",
    )
    .bind(session)
    .bind(channel)
    .bind(chat_id)
    .bind(sender_id)
    .fetch_all(pool)
    .await
}

/// How many tasks in this session have the exact title the human quoted as a prerequisite.
pub async fn count_matching_task(
    pool: &SqlitePool,
    session: &str,
    title: &str,
    source: Option<(&str, &str, &str)>,
) -> sqlx::Result<i64> {
    let (channel, chat, sender) = match source {
        Some((channel, chat, sender)) => (Some(channel), Some(chat), Some(sender)),
        None => (None, None, None),
    };
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM agent_tasks t
         WHERE t.session_id=? AND t.title=? AND (? IS NULL OR EXISTS(
             SELECT 1 FROM task_sources s WHERE s.task_id=t.id AND s.channel=?
                 AND s.chat_id=? AND s.sender_id=?))",
    )
    .bind(session)
    .bind(title)
    .bind(channel)
    .bind(channel)
    .bind(chat)
    .bind(sender)
    .fetch_one(pool)
    .await
}

/// The original human assignment a task was admitted with.
pub async fn handoff_for_task(
    pool: &SqlitePool,
    task: &str,
) -> sqlx::Result<Option<(String, String, String, String)>> {
    sqlx::query_as("SELECT message_id,instruction,context,evidence_json FROM conversation_handoffs WHERE task_id=?")
        .bind(task).fetch_optional(pool).await
}

/// The newest human amendments that have not yet been bound to a run.
pub async fn pending_amendments(
    pool: &SqlitePool,
    task: &str,
) -> sqlx::Result<Vec<(String, String)>> {
    sqlx::query_as("SELECT message_id,instruction FROM task_amendments WHERE task_id=? AND run_id IS NULL ORDER BY rowid DESC LIMIT 16")
        .bind(task).fetch_all(pool).await
}

pub async fn delegating_turn(
    pool: &SqlitePool,
    session: &str,
    run: Option<&str>,
    invocation: Option<&str>,
) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT c.turn_id FROM turn_checkpoints c JOIN tool_operations o ON o.turn_id=c.turn_id AND o.round_id=c.round_id
         WHERE c.session_id=? AND o.run_id IS ? AND o.status='intent' AND o.tool='delegate_task'
         AND ?=o.round_id||':'||o.execution_key")
        .bind(session).bind(run).bind(invocation).fetch_optional(pool).await
}
