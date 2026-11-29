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
