//! Shared correction, self-check and goal decisions for fresh and resumed general tasks.
mod assessment;

use self::assessment::assess;
use crate::measurement::RoundCtx;
use crate::progress::Progress;
pub use crate::round_ledger::RoundLedger;
use jeeves_loop::LoopResult;
use jeeves_provider::Resolved;
use jeeves_runtime::settlement::TaskDecision;
use jeeves_verification::verify::CommandRunner;
use std::{future::Future, path::PathBuf, sync::Arc, time::Instant};
/// A run that did real work but has no mechanical checks gets one round to compare its result
/// with the original request before it is delivered. A self-report is still not a measurement:
/// the output stays unverified, but obvious gaps are caught while the work is still open.
const SELF_CHECK: &str = "Self-check before delivery: re-read the original assignment above and check every requirement against what you actually produced. Open the files you wrote and rerun what can be rerun. Fix anything missing or wrong now. Then give the person the final result, and say plainly what you could not verify. Do not claim checks you did not run.";

pub struct TaskRounds<'a> {
    pub ledger: RoundLedger<'a>,
    pub home: &'a std::path::Path,
    pub assignment: &'a str,
    pub root: Option<PathBuf>,
    pub worktree: bool,
    pub max_rounds: i32,
    pub judge: &'a Resolved,
    pub planner: &'a Resolved,
    pub plan_enabled: bool,
    pub plan: Option<crate::planning::Plan>,
}

pub trait RoundOutput {
    fn result(&self) -> &LoopResult;
    fn research(&self) -> Option<Result<(), &'static str>> {
        None
    }
}

impl RoundOutput for LoopResult {
    fn result(&self) -> &LoopResult {
        self
    }
}

pub trait RoundHost: Send {
    type Output: RoundOutput + Send + Sync;
    type Error;
    fn next(
        &mut self,
        number: i32,
        message: &str,
    ) -> impl Future<Output = Result<Self::Output, Self::Error>> + Send;
    fn commands(&self) -> Option<Arc<dyn CommandRunner>> {
        None
    }
    fn scope(&self) -> Option<&dyn jeeves_verification::capability::EvidenceScopeService> {
        None
    }
    fn source_check(&self) -> Option<jeeves_verification::verify::SourceCheckFn> {
        None
    }
    fn goal(&self, _round: i32, _status: &str, _reason: &str) {}
}

pub struct DrivenTask<T> {
    pub full: T,
    pub decision: TaskDecision,
    pub goal_status: Option<String>,
    pub round_no: i32,
}

enum Action {
    Stop(TaskDecision, Option<String>),
    Correct(String),
    SelfCheck,
    Continue(String),
}

pub async fn drive<H: RoundHost>(
    mut ctx: TaskRounds<'_>,
    host: &mut H,
    mut full: H::Output,
    mut round_no: i32,
    mut started: Instant,
    mut wall_offset_ms: i64,
) -> Result<DrivenTask<H::Output>, H::Error> {
    let setup = async {
        let acceptance = ctx
            .ledger
            .task
            .map(|task| jeeves_verification::verify::parse_checked(&task.acceptance_json))
            .transpose()?
            .unwrap_or_default();
        let progress = ctx
            .ledger
            .restore_progress(round_no)
            .await
            .map_err(|error| format!("Cannot restore round progress: {error}"))?;
        Ok::<_, String>((acceptance, progress))
    }
    .await;
    let (acceptance, mut progress) = match setup {
        Ok(pair) => pair,
        Err(reason) => {
            return Ok(DrivenTask {
                full,
                decision: TaskDecision::NeedsAttention(reason),
                goal_status: Some("invalid-contract".into()),
                round_no,
            });
        }
    };
    let (decision, goal_status) = loop {
        let result = full.result();
        let (observation, checks) = match ctx
            .ledger
            .measure(
                round_no,
                RoundCtx {
                    commands: if acceptance.is_empty() {
                        None
                    } else {
                        host.commands()
                    },
                    source_check: host.source_check(),
                    acceptance: &acceptance,
                    verify_root: ctx.root.clone(),
                    research: full.research(),
                    started,
                    wall_offset_ms,
                },
                result,
            )
            .await
        {
            Ok(checks) => checks,
            Err(reason) => {
                break (
                    TaskDecision::NeedsAttention(reason),
                    Some("accounting-failed".into()),
                );
            }
        };
        let action = assess(
            &ctx,
            host,
            &full,
            &checks,
            &observation,
            &mut progress,
            round_no,
        )
        .await;
        if let Action::Stop(decision, status) = action {
            if let Err(error) = ctx.ledger.commit_checks(&result.round_id, &checks).await {
                break (
                    TaskDecision::NeedsAttention(format!(
                        "Acceptance evidence could not be committed: {error}"
                    )),
                    Some("accounting-failed".into()),
                );
            }
            if matches!(decision, TaskDecision::Done)
                && let Err(error) = ctx
                    .ledger
                    .verify_delivery(host.scope(), ctx.home, &result.reply)
                    .await
            {
                let prefix = host
                    .scope()
                    .map(|s| s.review_prefix())
                    .unwrap_or("Evidence grant requires review");
                break (
                    TaskDecision::NeedsAttention(format!("{prefix}: {error}")),
                    Some("evidence-review".into()),
                );
            }
            break (decision, status);
        }
        let (feedback, revision) = match &action {
            Action::Correct(reason) => (
                format!("Acceptance did not pass: {reason}"),
                Some(reason.as_str()),
            ),
            Action::SelfCheck => (SELF_CHECK.to_owned(), None),
            Action::Continue(reason) => (reason.clone(), None),
            Action::Stop(..) => unreachable!(),
        };
        if let Some(failure) = revision {
            ctx.plan = crate::planning::revise_plan(
                &ctx.ledger,
                ctx.plan_enabled,
                ctx.planner,
                &acceptance,
                ctx.plan.take(),
                failure,
            )
            .await;
        }
        let message = format!(
            "Original assignment:\n{}\n\nContinue from recorded progress, respecting subsequent human decisions. Verify the remaining work before reporting completion.\nRound feedback: {feedback}",
            ctx.assignment
        );
        let message = crate::planning::with_plan(message, ctx.plan.as_ref());
        let next = round_no + 1;
        if let Err(error) = ctx
            .ledger
            .advance(
                &full.result().round_id,
                next,
                &message,
                &progress,
                &checks,
                matches!(action, Action::SelfCheck),
            )
            .await
        {
            break (
                TaskDecision::NeedsAttention(format!("Cannot commit next task round: {error}")),
                Some("checkpoint-failed".into()),
            );
        }
        round_no = next;
        started = Instant::now();
        wall_offset_ms = 0;
        full = host.next(round_no, &message).await?;
    };
    Ok(DrivenTask {
        full,
        decision,
        goal_status,
        round_no,
    })
}
