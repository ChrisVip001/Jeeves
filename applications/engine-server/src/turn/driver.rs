//! Workbench ports for the shared general-task round driver.
use super::{FullTurn, TurnFrame, checkpoint_outlet, fail_turn, full_turn};
use crate::Server;
pub(crate) use jeeves_harness::driver::DrivenTask;
use jeeves_harness::driver::{RoundHost, RoundLedger, RoundOutput, TaskRounds};
use jeeves_protocol::ErrorObject;
use jeeves_provider::Resolved;
use jeeves_state::TaskRow;

pub(crate) struct DriveTask<'a> {
    pub server: &'a Server,
    pub resolved: &'a Resolved,
    pub task: Option<TaskRow>,
    pub assignment: &'a str,
    pub run_id: Option<String>,
    pub frame: TurnFrame<'a>,
    pub plan: Option<jeeves_agent::plan::Plan>,
    pub round_no: i32,
    pub max_rounds: i32,
    pub started: std::time::Instant,
    pub wall_offset_ms: i64,
}

impl RoundOutput for FullTurn {
    fn result(&self) -> &jeeves_loop::LoopResult {
        &self.result
    }
    fn research(&self) -> Option<Result<(), &'static str>> {
        self.verification
    }
}

impl RoundHost for DriveTask<'_> {
    type Output = FullTurn;
    type Error = ErrorObject;
    async fn next(&mut self, number: i32, message: &str) -> Result<FullTurn, ErrorObject> {
        self.frame.checkpoint = Some(checkpoint_outlet(
            self.server,
            self.frame.sink,
            self.frame.turn_id,
            self.frame.session_id,
            self.assignment,
            self.run_id.as_deref(),
            number,
        ));
        match full_turn(
            self.server,
            self.resolved,
            message,
            Vec::new(),
            self.frame.clone(),
            None,
        )
        .await
        {
            Ok(full) => Ok(full),
            Err(e) => {
                fail_turn(
                    self.server,
                    self.frame.sink,
                    self.frame.turn_id,
                    self.run_id.as_deref(),
                    self.task.as_ref().map(|t| t.id.as_str()),
                    &e.message,
                )
                .await;
                Err(e)
            }
        }
    }
    fn commands(&self) -> Option<std::sync::Arc<dyn jeeves_verification::verify::CommandRunner>> {
        super::accounting::verification_runner(self.server, &self.frame, self.task.as_ref())
    }
    fn scope(&self) -> Option<&dyn jeeves_capability::EvidenceScopeService> {
        Some(&jeeves_research_pack::ResearchScopeService)
    }
    fn source_check(&self) -> Option<jeeves_verification::verify::SourceCheckFn> {
        Some(jeeves_research::check)
    }
    fn goal(&self, round: i32, status: &str, reason: &str) {
        super::history::notify_goal(
            self.frame.sink,
            self.frame.turn_id,
            round,
            self.max_rounds,
            status,
            reason,
        );
    }
}

pub(crate) async fn drive_task(
    mut host: DriveTask<'_>,
    full: FullTurn,
) -> Result<DrivenTask<FullTurn>, ErrorObject> {
    let task = host.task.clone();
    let run = host.run_id.clone();
    let frame = host.frame.clone();
    let server = host.server;
    let judge = super::meter::metered(
        &server.engine.pool,
        host.resolved,
        frame.session_id,
        frame.turn_id,
        run.as_deref(),
        "evaluation",
    );
    let planner = super::meter::metered(
        &server.engine.pool,
        host.resolved,
        frame.session_id,
        frame.turn_id,
        run.as_deref(),
        "planning",
    );
    let settings = server.settings();
    let rounds = TaskRounds {
        home: &settings.home,
        ledger: RoundLedger::new(
            &server.engine.pool,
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
        plan_enabled: server.settings().plan_enabled,
        plan: host.plan.take(),
    };
    let (round, started, offset) = (host.round_no, host.started, host.wall_offset_ms);
    jeeves_harness::driver::drive(rounds, &mut host, full, round, started, offset).await
}
