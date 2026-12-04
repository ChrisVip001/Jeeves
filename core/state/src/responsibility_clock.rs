//! Advance the timer and record the exact due occurrence in the same transaction.
use crate::responsibility_runs::{Occurrence, admit_on};
use sqlx::SqlitePool;

pub struct Claim<'a> {
    pub id: &'a str,
    pub revision: i32,
    pub due: i64,
    pub selected: i64,
    pub next: Option<i64>,
    pub now: i64,
    pub recent: bool,
}

pub async fn admit(pool: &SqlitePool, claim: Claim<'_>) -> Result<bool, sqlx::Error> {
    let Claim {
        id,
        revision,
        due,
        selected,
        next,
        now,
        recent,
    } = claim;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let changed = sqlx::query(
        "UPDATE personal_ops_responsibilities SET next_due_ms=?,last_slot=? WHERE id=? AND revision=?
             AND status='active' AND expires_ms>? AND next_due_ms=?",
    )
    .bind(next)
    .bind(selected.div_euclid(60_000))
    .bind(id)
    .bind(revision)
    .bind(now)
    .bind(due)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if changed {
        admit_on(
            &mut tx,
            Occurrence {
                id,
                key: &format!("responsibility:{id}:time:{selected}"),
                revision,
                due_ms: Some(selected),
                data: None,
                skip: (!recent).then_some("Outside the catch-up window or paused at this slot"),
            },
        )
        .await?;
    }
    tx.commit().await?;
    Ok(changed)
}
