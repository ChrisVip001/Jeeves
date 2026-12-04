//! Runtime-bound Harness invocation for a complete, authorized turn.
use anyhow::{Result, ensure};
use jeeves_config::Settings;
use jeeves_harness::{Reasoning, Round, RoundResult};
use jeeves_kernel::{domain::Operation, graph::AgentStep};
use jeeves_provider::{Resolved, StopReason};
use jeeves_state::{Chat, Episodes, Facts};
use jeeves_tools::{ToolCtx, ToolRegistry};
use std::collections::BTreeSet;
use tokio::time::{Duration, Instant};

pub struct Turn<'a> {
    pub round: Round,
    pub model: &'a Resolved,
    pub tools: &'a ToolRegistry,
    pub context: ToolCtx,
    pub settings: &'a Settings,
    pub output_ceiling: i32,
    pub reasoning: Reasoning<'a>,
}

impl Turn<'_> {
    pub async fn execute(self) -> Result<RoundResult> {
        self.round
            .execute(
                self.model,
                self.tools,
                self.context,
                self.settings,
                self.output_ceiling,
                self.reasoning,
            )
            .await
    }
}

pub type Advancing<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<Advance>> + Send + 'a>>;

pub trait ExecutionMode: jeeves_kernel::strategy::ModeIdentity {
    fn id(&self) -> &'static str;
    fn advance<'a>(&'a self, run: &'a mut RunContext<'_>) -> Advancing<'a>;
}

pub enum Advance {
    Turn(Box<RoundResult>),
    Task(Box<crate::runtime_engine::RunOutcome>),
    Decision(Box<jeeves_kernel::strategy::StrategyDecision>),
}

pub struct TaskRun<'a> {
    pub(crate) engine: &'a crate::runtime_engine::RuntimeEngine,
    pub(crate) owner: &'a str,
    pub(crate) run: &'a str,
    pub(crate) dispatcher: &'a dyn crate::runtime_engine::ToolDispatcher,
    pub(crate) verifier: &'a dyn jeeves_kernel::strategy::VerifierContract,
    pub(crate) caps: &'a [jeeves_kernel::strategy::CapabilityPackSpec],
}

pub enum RunContext<'a> {
    Turn(Option<Box<Turn<'a>>>),
    Task(TaskRun<'a>),
    Checkpoint(&'a jeeves_kernel::strategy::StrategyInput),
}

impl RunContext<'_> {
    pub fn has_turn(&self) -> bool {
        matches!(self, Self::Turn(_))
    }
    pub async fn harness(&mut self) -> Result<Advance> {
        let Self::Turn(turn) = self else {
            anyhow::bail!("No assembled Harness turn")
        };
        let turn = turn
            .take()
            .ok_or_else(|| anyhow::anyhow!("Turn already consumed"))?;
        Ok(Advance::Turn(Box::new(turn.execute().await?)))
    }
    pub async fn drive(&self, policy: &dyn jeeves_kernel::strategy::StepPolicy) -> Result<Advance> {
        if let Self::Checkpoint(input) = self {
            return Ok(Advance::Decision(Box::new(policy.plan_step(input)?)));
        }
        let Self::Task(task) = self else {
            anyhow::bail!("No durable run binding")
        };
        Ok(Advance::Task(Box::new(
            task.engine
                .drive_steps(
                    task.owner,
                    task.run,
                    policy,
                    task.dispatcher,
                    task.verifier,
                    task.caps,
                )
                .await?,
        )))
    }
}

impl crate::runtime_engine::RuntimeEngine {
    fn check_turn_scope(&self, turn: &Turn<'_>) -> Result<()> {
        let scope = self.pool.connect_options();
        ensure!(
            turn.context.chat.pool().connect_options().get_filename() == scope.get_filename()
                && turn
                    .round
                    .task_store
                    .as_ref()
                    .is_none_or(
                        |store| store.connect_options().get_filename() == scope.get_filename()
                    ),
            "Turn belongs to another state scope"
        );
        Ok(())
    }
    pub async fn execute_turn(
        &self,
        mode: &dyn ExecutionMode,
        turn: Turn<'_>,
    ) -> Result<RoundResult> {
        self.check_turn_scope(&turn)?;
        let mut ctx = RunContext::Turn(Some(Box::new(turn)));
        match crate::runtime_engine::RuntimeEngine::advance(mode, &mut ctx).await? {
            Advance::Turn(result) => Ok(*result),
            _ => anyhow::bail!("Execution mode returned a durable outcome for a turn"),
        }
    }
}

pub struct AgentInput {
    pub model: Resolved,
    pub settings: Settings,
    pub output_ceiling: i32,
    pub message: String,
    pub tools: ToolRegistry,
}

impl crate::runtime_engine::RuntimeEngine {
    pub(crate) async fn run_agent(
        &self,
        owner: &str,
        op: &Operation,
        grants: &BTreeSet<String>,
        step: AgentStep,
        input: AgentInput,
    ) -> Result<(String, u32)> {
        let pool = &self.pool;
        ensure!(
            step.acceptance == "nonempty_text",
            "Unregistered agent acceptance criterion"
        );
        ensure!(
            step.tokens > 0 && step.wall_ms > 0 && step.calls > 0,
            "Invalid agent budget"
        );
        for tool in &step.tools {
            ensure!(
                grants.contains(tool)
                    && input.tools.get(tool).is_some()
                    && input.tools.effect(tool).is_read(),
                "Agent node lacks a registered read grant for {tool}"
            );
        }
        let mut tools = input.tools.clone();
        for name in input.tools.names() {
            if !step.tools.contains(name) {
                tools = tools.without(name);
            }
        }
        let estimate = jeeves_provider::tokens::estimate_text(&input.message)
            + jeeves_provider::tokens::estimate_text(&step.goal)
            + jeeves_provider::tokens::estimate_tools(&tools.schemas());
        ensure!(
            estimate < step.tokens as usize,
            "Agent node input exceeds token budget"
        );
        let ceiling = input
            .output_ceiling
            .min(i32::try_from(step.tokens as usize - estimate).unwrap_or(i32::MAX));
        let deadline = Instant::now() + Duration::from_millis(u64::from(step.wall_ms));
        let ctx = crate::tools::tool_ctx(
            &Facts::new(pool.clone()),
            &Episodes::new(pool.clone()),
            &Chat::new(pool.clone()),
            &input.settings,
            crate::tools::Injections {
                session_id: owner.into(),
                ..Default::default()
            },
        );
        let model = jeeves_provider::meter::metered(
            pool,
            &input.model,
            owner,
            &op.id,
            Some(&op.run_id),
            "workflow_agent",
        );
        let model = jeeves_provider::budget::limited(model, step.calls, step.tokens);
        let turn = Turn {
            round: Round {
                message: input.message,
                system: step.goal,
                limits: Some(jeeves_loop::budget::RunLimits {
                    tokens: Some(i64::from(step.tokens)),
                    tools: (!step.tools.is_empty()).then_some(step.tool_calls as usize),
                    deadline: Some(deadline),
                }),
                ..Default::default()
            },
            model: &model,
            tools: &tools,
            context: ctx,
            settings: &input.settings,
            output_ceiling: ceiling,
            reasoning: Reasoning::default(),
        };
        self.check_turn_scope(&turn)?;
        let result = tokio::time::timeout_at(deadline, turn.execute())
            .await
            .map_err(|_| anyhow::anyhow!("Agent node time budget exhausted"))??
            .result;
        ensure!(
            result.stop_reason == StopReason::EndTurn
                && result.stop_detail.is_none()
                && !result.interrupted
                && !result.reply.trim().is_empty(),
            "Agent node failed its acceptance criterion"
        );
        Ok((result.reply, u32::try_from(result.tool_calls.len())?))
    }
}
