//! Storage capabilities of a single multi-round execution.
use crate::measurement::{RoundCtx, account_round, observe_round};
use crate::planning::Plan;
use crate::progress::Progress;
use jeeves_loop::LoopResult;
use jeeves_state::{
    Chat, Events, JobRow, Jobs, Steps, TaskRow, Tasks, external_waits::ExternalWaits,
};
use jeeves_verify::{observe::Observation, verify::CheckResult};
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
        scope: Option<&dyn jeeves_verify::capability::EvidenceScopeService>,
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
            Some(run) => jeeves_state::amendments::list(self.pool, run).await,
            None => Ok(Vec::new()),
        }
    }

    pub(crate) async fn recent_history(&self) -> anyhow::Result<Vec<(String, String)>> {
        if self.task.is_some_and(|t| t.evidence_only) {
            return Ok(Vec::new());
        }
        Chat::new(self.pool.clone())
            .recent_exchanges(self.session, crate::judge::JUDGE_EXCHANGES + 1)
            .await
    }

    pub(crate) async fn save_plan(&self, task: &str, plan: &Plan) -> Result<(), String> {
        crate::planning::record(&Steps::new(self.pool.clone()), task, plan).await
    }

    pub(crate) async fn restore_progress(&self, round: i32) -> anyhow::Result<Progress> {
        let Some(run) = self.run_id else {
            return Ok(Progress::default());
        };
        let events = Events::new(self.pool.clone());
        if let Some(json) = events.latest_detail(run, "round_continuation").await? {
            return Ok(serde_json::from_str(&json)?);
        }
        let self_checked = round > 1 && events.has_kind(run, "self_check").await?;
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
        let messages = serde_json::to_string(&[jeeves_model::Message::user_text(message)])?;
        let seed = jeeves_state::ledger::digest_of(previous.as_bytes());
        let owned = jeeves_state::Checkpoints::begin_next_round_on(
            &mut tx,
            self.turn,
            run,
            self.session,
            &task.id,
            previous,
            next,
            &format!("continuation-{seed}"),
            &messages,
        )
        .await?;
        anyhow::ensure!(owned, "The prior round no longer owns this checkpoint");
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
