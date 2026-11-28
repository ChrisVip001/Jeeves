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
        self,
        model: &Resolved,
        registry: &ToolRegistry,
        ctx: ToolCtx,
        settings: &Settings,
        output_ceiling: i32,
        reasoning: Reasoning<'_>,
    ) -> anyhow::Result<LoopResult> {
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
