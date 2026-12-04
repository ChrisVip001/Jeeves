//! Workbench ports for the shared general-task round driver.
use crate::turn_execution::{FullTurn, TurnExecutionHost, full_turn};
use crate::turn_lifecycle::{checkpoint_outlet, fail_turn};
use jeeves_harness::driver::{DrivenTask, RoundHost, RoundLedger, TaskRounds};
use jeeves_model::Resolved;
use jeeves_model::meter;
use jeeves_protocol::ErrorObject;
use jeeves_runtime::turn_history::notify_goal;
use jeeves_state::TaskRow;

pub struct DriveTask<'a, H: TurnExecutionHost> {
    pub host: &'a H,
    pub resolved: &'a Resolved,
    pub task: Option<TaskRow>,
    pub assignment: &'a str,
    pub run_id: Option<String>,
    pub frame: jeeves_runtime::turn_context::TurnFrame<'a>,
    pub plan: Option<jeeves_harness::planning::Plan>,
    pub round_no: i32,
    pub max_rounds: i32,
    pub started: std::time::Instant,
    pub wall_offset_ms: i64,
}

impl<H: TurnExecutionHost> RoundHost for DriveTask<'_, H> {
    type Output = FullTurn;
    type Error = ErrorObject;

    async fn next(&mut self, number: i32, message: &str) -> Result<FullTurn, ErrorObject> {
        self.frame.checkpoint = Some(checkpoint_outlet(
            self.host,
            self.frame.sink,
            self.frame.turn_id,
            self.frame.session_id,
            self.assignment,
            self.run_id.as_deref(),
            number,
        ));
        match full_turn(
            self.host,
            self.resolved,
            message,
            None,
            Vec::new(),
            self.frame.clone(),
            None,
        )
        .await
        {
            Ok(full) => Ok(full),
            Err(error) => {
                fail_turn(
                    self.host,
                    self.frame.sink,
                    self.frame.turn_id,
                    self.run_id.as_deref(),
                    self.task.as_ref().map(|task| task.id.as_str()),
                    &error.message,
                )
                .await;
                Err(error)
            }
        }
    }

    fn commands(&self) -> Option<std::sync::Arc<dyn jeeves_verify::verify::CommandRunner>> {
        self.host.verification_runner(
            self.frame.session_id,
            self.frame.turn_id,
            self.frame.sink,
            self.frame.turn_cwd.as_deref(),
            self.task.as_ref(),
        )
    }

    fn scope(&self) -> Option<&dyn jeeves_verify::capability::EvidenceScopeService> {
        self.host.research_scope()
    }

    fn source_check(&self) -> Option<jeeves_verify::verify::SourceCheckFn> {
        self.host.source_check()
    }

    fn goal(&self, round: i32, status: &str, reason: &str) {
        notify_goal(
            self.frame.sink,
            self.frame.turn_id,
            round,
            self.max_rounds,
            status,
            reason,
        );
    }
}

pub async fn drive_task<H: TurnExecutionHost>(
    mut host: DriveTask<'_, H>,
    full: FullTurn,
) -> Result<DrivenTask<FullTurn>, ErrorObject> {
    let task = host.task.clone();
    let run = host.run_id.clone();
    let frame = host.frame.clone();
    let host_ref = host.host;
    let judge = meter::metered(
        host_ref.pool(),
        host.resolved,
        frame.session_id,
        frame.turn_id,
        run.as_deref(),
        "evaluation",
    );
    let planner = meter::metered(
        host_ref.pool(),
        host.resolved,
        frame.session_id,
        frame.turn_id,
        run.as_deref(),
        "planning",
    );
    let settings = host_ref.settings();
    let rounds = TaskRounds {
        home: &settings.home,
        ledger: RoundLedger::new(
            host_ref.pool(),
            task.as_ref(),
            run.as_deref(),
            frame.session_id,
            frame.turn_id,
        ),
        assignment: host.assignment,
        root: frame.turn_cwd,
        worktree: frame.worktree.is_some(),
        max_rounds: host.max_rounds,
        judge: &judge,
        planner: &planner,
        plan_enabled: settings.planner() == jeeves_config::profile::Planner::Adaptive,
        plan: host.plan.take(),
    };
    let (round, started, offset) = (host.round_no, host.started, host.wall_offset_ms);
    jeeves_harness::driver::drive(rounds, &mut host, full, round, started, offset).await
}
