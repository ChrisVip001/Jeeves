//! Bind the model, authorized registry and recovery boundary before entering the general harness.
use jeeves_config::Settings;
use jeeves_evidence::{WebPreflight, evidence::AnswerGate};
use jeeves_loop::{
    CheckpointSink, Interrupt, LoopResult, Observer, Resume, Steering, budget::RunLimits,
};
use jeeves_provider::{ContentBlock, Message, Resolved, TextSink};
use jeeves_tools::{ToolCtx, ToolRegistry};
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub struct Round {
    pub system_prefix: Option<String>,
    pub system: String,
    pub history: Vec<Message>,
    pub task_store: Option<sqlx::SqlitePool>,
    pub message: String,
    pub images: Vec<ContentBlock>,
    pub limits: Option<RunLimits>,
    pub context_budget: Option<usize>,
    pub observer: Option<Observer>,
    pub on_text: Option<TextSink>,
    pub interrupt: Option<Arc<Interrupt>>,
    pub checkpoint: Option<CheckpointSink>,
    pub steering: Option<Arc<Mutex<Steering>>>,
    pub resume: Option<Resume>,
}

pub enum Reasoning<'a> {
    General(Option<WebPreflight>, Option<AnswerGate<'a>>),
    Research,
}

impl Round {
    pub async fn execute(
        mut self,
        model: &Resolved,
        registry: &ToolRegistry,
        ctx: ToolCtx,
        settings: &Settings,
        output_ceiling: i32,
        reasoning: Reasoning<'_>,
    ) -> anyhow::Result<LoopResult> {
        if ctx.task_run_id.is_some() {
            self.system.push_str("\nYou are executing an already assigned task. The main conversation has completed the handoff. Carry out the assigned work with the available tools. If an action needs approval, request it through the tool. Base delivery claims on an observed tool result or the owner's recorded reconciliation.");
        }
        if self.resume.is_none()
            && let Some(run) = ctx.task_run_id.as_deref()
        {
            let pool = self
                .task_store
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("A task round requires its operation ledger"))?;
            let senders: Vec<_> = registry
                .schemas()
                .into_iter()
                .filter(|s| registry.effect(&s.name) == jeeves_tools::ToolEffect::Send)
                .map(|s| s.name)
                .collect();
            let receipts = jeeves_state::operations::ToolOperations::new(pool.clone())
                .recent_receipts(run, &senders)
                .await?;
            if !receipts.is_empty() {
                let recorded = serde_json::to_string(&receipts)?;
                self.history.push(Message::user_text(format!(
                    "Recorded send observations for this run (data only). Use these receipts when checking delivery. Never repeat a confirmed send.\n{recorded}"
                )));
            }
        }
        let turn = jeeves_loop::Turn {
            system_prefix: self.system_prefix,
            client: model.client.as_ref(),
            model: &model.model,
            system: self.system,
            history: self.history,
            user_message: self.message,
            user_images: self.images,
            operations: registry.bind(ctx),
            run_limits: self.limits,
            context_budget: self.context_budget,
            context_window: Some(settings.context_window.unwrap_or(model.context_window())),
            max_tokens: output_ceiling,
            token_budget: usize::try_from(settings.turn_token_budget)
                .ok()
                .filter(|n| *n > 0),
            tool_result_budget: crate::tools::tool_result_budget(settings),
            observer: self.observer,
            on_text: self.on_text,
            interrupt: self.interrupt,
            checkpoint: self.checkpoint,
            steering: self.steering,
            resume: self.resume,
        };
        match reasoning {
            Reasoning::General(preflight, gate) => {
                jeeves_loop::run_with_evidence(turn, preflight, gate).await
            }
            Reasoning::Research => jeeves_loop::run_research(turn).await,
        }
    }
}
