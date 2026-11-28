//! Stops a task that keeps correcting without getting anywhere, instead of spending every
//! remaining round on the same failure.

use crate::driver::TaskRounds;
use jeeves_state::Events;

/// Consecutive stalled correction rounds after which the task goes back to the person.
const MAX_STALLS: u32 = 2;

/// Tracks the feedback each round of one run ended with.
#[derive(Default, serde::Serialize, serde::Deserialize)]
pub(super) struct Progress {
    pub(super) self_checked: bool,
    last: Option<String>,
    stalls: u32,
}

impl Progress {
    pub(super) async fn restore(
        pool: &sqlx::SqlitePool,
        run: Option<&str>,
        round: i32,
    ) -> anyhow::Result<Self> {
        let Some(run) = run else {
            return Ok(Self::default());
        };
        let saved: Option<String> = sqlx::query_scalar(
            "SELECT detail FROM task_events WHERE run_id=? AND kind='round_continuation' ORDER BY seq DESC LIMIT 1",
        )
        .bind(run)
        .fetch_optional(pool)
        .await?;
        if let Some(json) = saved {
            return Ok(serde_json::from_str(&json)?);
        }
        let self_checked = round > 1
            && sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM task_events WHERE run_id=? AND kind='self_check')",
            )
            .bind(run)
            .fetch_one(pool)
            .await?;
        Ok(Self {
            self_checked,
            ..Default::default()
        })
    }

    /// Records the feedback a finished round ended with and whether it ran any tool successfully.
    /// The first round only sets the baseline. A later round stalls when it ends with the same
    /// feedback as the round before it or did no work; any other round resets the count.
    /// Returns true once `MAX_STALLS` stalled rounds come in a row.
    pub(super) fn stalled(&mut self, feedback: &str, worked: bool) -> bool {
        let feedback = normalise(feedback);
        if let Some(last) = &self.last {
            if *last == feedback || !worked {
                self.stalls += 1;
            } else {
                self.stalls = 0;
            }
        }
        self.last = Some(feedback);
        self.stalls >= MAX_STALLS
    }
}

fn normalise(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

pub(super) async fn advance(
    ctx: &TaskRounds<'_>,
    previous: &str,
    next: i32,
    message: &str,
    progress: &Progress,
    checks: &[jeeves_verification::verify::CheckResult],
    self_check: bool,
) -> anyhow::Result<()> {
    let run = ctx
        .run_id
        .ok_or_else(|| anyhow::anyhow!("Missing continuation run"))?;
    let task = ctx
        .task
        .ok_or_else(|| anyhow::anyhow!("Missing continuation task"))?;
    let mut tx = ctx.pool.begin_with("BEGIN IMMEDIATE").await?;
    crate::measurement::record_checks(&mut tx, task, run, previous, checks).await?;
    jeeves_state::operations::require_settled(&mut tx, run).await?;
    let messages = serde_json::to_string(&[jeeves_provider::Message::user_text(message)])?;
    let seed = jeeves_state::ledger::digest_of(previous.as_bytes());
    let changed = sqlx::query(
        "UPDATE turn_checkpoints SET round_no=?,round_id=?,messages_json=?,iterations=0,
        operation_step=0,step_seq=0,usage_json='{}',start_input_json=NULL,updated_at=datetime('now')
        WHERE turn_id=? AND run_id=? AND session_id=? AND status='open' AND round_id=?
        AND EXISTS(SELECT 1 FROM agent_tasks WHERE id=? AND current_turn_id=? AND status='running')",
    )
        .bind(next)
    .bind(format!("continuation-{seed}"))
    .bind(messages)
    .bind(ctx.turn)
    .bind(run)
    .bind(ctx.session)
    .bind(previous)
    .bind(&task.id)
    .bind(ctx.turn)
    .execute(&mut *tx)
    .await?;
    anyhow::ensure!(
        changed.rows_affected() == 1,
        "The prior round no longer owns this checkpoint"
    );
    Events::append_on(
        &mut tx,
        &task.id,
        Some(run),
        "round_continuation",
        Some(&serde_json::to_string(progress)?),
    )
    .await?;
    if self_check {
        Events::append_on(
            &mut tx,
            &task.id,
            Some(run),
            "self_check",
            Some("review against the request before delivery"),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::Progress;

    #[test]
    fn the_same_failure_twice_after_the_first_round_is_a_stall() {
        let mut progress = Progress::default();
        assert!(!progress.stalled("notes.md lacks Agenda", true));
        assert!(!progress.stalled("notes.md  lacks agenda", true));
        assert!(progress.stalled("notes.md lacks Agenda", true));
    }

    #[test]
    fn a_round_that_did_nothing_stalls_even_with_new_feedback() {
        let mut progress = Progress::default();
        assert!(!progress.stalled("first", false));
        assert!(!progress.stalled("second", false));
        assert!(progress.stalled("third", false));
    }

    #[test]
    fn a_round_with_new_feedback_and_work_resets_the_count() {
        let mut progress = Progress::default();
        assert!(!progress.stalled("a", true));
        assert!(!progress.stalled("a", true));
        assert!(!progress.stalled("b", true));
        assert!(!progress.stalled("b", true));
        assert!(progress.stalled("b", true));
    }
}
