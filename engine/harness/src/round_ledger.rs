//! Storage capabilities of a single multi-round execution.
use crate::measurement::{RoundCtx, account_round, observe_round};
use crate::planning::Plan;
use crate::progress::Progress;
use jeeves_loop::LoopResult;
use jeeves_state::{
    Chat, Events, JobRow, Jobs, Steps, TaskRow, Tasks, external_waits::ExternalWaits,
};
use jeeves_verification::{observe::Observation, verify::CheckResult};
use sqlx::SqlitePool;

pub struct RoundLedger<'a> {
    pool: &'a SqlitePool,
    pub(crate) task: Option<&'a TaskRow>,
    pub(crate) run_id: Option<&'a str>,
    session: &'a str,
    turn: &'a str,
}

impl<'a> RoundLedger<'a> {
    pub fn new(
        pool: &'a SqlitePool,
        task: Option<&'a TaskRow>,
        run_id: Option<&'a str>,
        session: &'a str,
        turn: &'a str,
    ) -> Self {
        Self {
            pool,
            task,
            run_id,
            session,
            turn,
        }
    }

    pub(crate) async fn measure(
        &self,
        round: i32,
        ctx: RoundCtx<'_>,
        result: &LoopResult,
    ) -> Result<(Observation, Vec<CheckResult>), String> {
        let observation = observe_round(
            self.pool,
            self.turn,
            &result.round_id,
            ctx.verify_root.as_deref(),
        )
        .await?;
        if let Some(task) = self.task {
            Tasks::new(self.pool.clone())
                .record_round(&task.id, round)
                .await
                .map_err(|e| format!("Cannot record task round: {e}"))?;
        }
        let checks =
            account_round(self.pool, self.task, self.run_id, ctx, &observation, result).await?;
        Ok((observation, checks))
    }

    pub(crate) async fn verify_delivery(
        &self,
        scope: Option<&dyn jeeves_verification::capability::EvidenceScopeService>,
        home: &std::path::Path,
        reply: &str,
    ) -> anyhow::Result<()> {
        if let Some(task) = self.task.filter(|task| task.evidence_only) {
            let run = self
                .run_id
                .ok_or_else(|| anyhow::anyhow!("Missing evidence Run"))?;
            let service = scope.ok_or_else(|| {
                anyhow::anyhow!("Missing evidence scope verifier for evidence-only task")
            })?;
            service
                .verify_delivery(self.pool, &task.id, run, home, reply)
                .await?;
        }
        Ok(())
    }

    pub(crate) async fn current_task(&self, id: &str) -> anyhow::Result<Option<TaskRow>> {
        Tasks::new(self.pool.clone()).get(id).await
    }

    pub(crate) async fn record_budget_stop(&self, id: &str, reason: &str) -> anyhow::Result<()> {
        Events::new(self.pool.clone())
            .append(id, self.run_id, "budget", Some(reason))
            .await?;
        Ok(())
    }

    pub(crate) async fn jobs(&self, task: &str) -> anyhow::Result<Vec<JobRow>> {
        Jobs::new(self.pool.clone()).for_task(task).await
    }

    pub(crate) async fn pending_input(&self, task: &str) -> Result<Option<PendingInput>, String> {
        let waits = ExternalWaits::new(self.pool.clone());
        let input = waits
            .awaiting(task, self.run_id)
            .await
            .map_err(|e| format!("Cannot verify task input condition: {e}"))?;
        let Some(input) = input else { return Ok(None) };
        let expired = waits
            .expired(task)
            .await
            .map_err(|e| format!("Cannot verify task input deadline: {e}"))?;
        Ok(Some(if expired {
            PendingInput::Expired
        } else {
            PendingInput::Waiting(input.condition_id)
        }))
    }

    pub(crate) async fn revisions(&self) -> anyhow::Result<Vec<String>> {
        match self.run_id {
            Some(run) => jeeves_runtime::revisions::list(self.pool, run).await,
            None => Ok(Vec::new()),
        }
    }

    pub(crate) async fn recent_history(&self) -> anyhow::Result<Vec<(String, String)>> {
        if self.task.is_some_and(|t| t.evidence_only) {
            return Ok(Vec::new());
        }
        Chat::new(self.pool.clone())
            .session_history(self.session)
            .await
    }

    pub(crate) async fn save_plan(&self, task: &str, plan: &Plan) -> Result<(), String> {
        crate::planning::record(&Steps::new(self.pool.clone()), task, plan).await
    }

    pub(crate) async fn restore_progress(&self, round: i32) -> anyhow::Result<Progress> {
        let Some(run) = self.run_id else {
            return Ok(Progress::default());
        };
        let saved: Option<String> = sqlx::query_scalar(
            "SELECT detail FROM task_events WHERE run_id=? AND kind='round_continuation' ORDER BY seq DESC LIMIT 1",
        )
        .bind(run)
        .fetch_optional(self.pool)
        .await?;
        if let Some(json) = saved {
            return Ok(serde_json::from_str(&json)?);
        }
        let self_checked = round > 1
            && sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM task_events WHERE run_id=? AND kind='self_check')",
            )
            .bind(run)
            .fetch_one(self.pool)
            .await?;
        Ok(Progress::restored(self_checked))
    }

    pub(crate) async fn commit_checks(
        &self,
        round: &str,
        checks: &[CheckResult],
    ) -> anyhow::Result<()> {
        if checks.is_empty() {
            return Ok(());
        }
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        crate::measurement::record_checks(
            &mut tx,
            self.task
                .ok_or_else(|| anyhow::anyhow!("Missing verified task"))?,
            self.run_id
                .ok_or_else(|| anyhow::anyhow!("Missing verified run"))?,
            round,
            checks,
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub(crate) async fn advance(
        &self,
        previous: &str,
        next: i32,
        message: &str,
        progress: &Progress,
        checks: &[CheckResult],
        self_check: bool,
    ) -> anyhow::Result<()> {
        let run = self
            .run_id
            .ok_or_else(|| anyhow::anyhow!("Missing continuation run"))?;
        let task = self
            .task
            .ok_or_else(|| anyhow::anyhow!("Missing continuation task"))?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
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
        .bind(self.turn)
        .bind(run)
        .bind(self.session)
        .bind(previous)
        .bind(&task.id)
        .bind(self.turn)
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
}

pub(crate) enum PendingInput {
    Expired,
    Waiting(String),
}
