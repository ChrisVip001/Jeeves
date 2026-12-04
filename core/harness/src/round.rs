//! Bind the model, authorized registry and recovery boundary before entering the general harness.
use jeeves_config::Settings;
use jeeves_loop::{
    CheckpointSink, Interrupt, LoopResult, Observer, Resume, Steering, budget::RunLimits,
};
use jeeves_provider::{ContentBlock, Message, Resolved, TextSink};
use jeeves_tools::{ToolCtx, ToolRegistry};
use std::sync::{Arc, Mutex};

pub use jeeves_context::budget_tokens;

#[derive(Default)]
pub struct Round {
    pub system_prefix: Option<String>,
    pub system: String,
    pub history: Vec<Message>,
    pub task_store: Option<sqlx::SqlitePool>,
    pub message: String,
    pub images: Vec<ContentBlock>,
    pub limits: Option<RunLimits>,
    pub context_factor: Option<f64>,
    pub observer: Option<Observer>,
    pub on_text: Option<TextSink>,
    pub interrupt: Option<Arc<Interrupt>>,
    pub checkpoint: Option<CheckpointSink>,
    pub steering: Option<Arc<Mutex<Steering>>>,
    pub resume: Option<Resume>,
    pub completion_check: Option<jeeves_loop::CompletionCheck>,
    /// The lifecycle hooks whose Stop event can send the model back before the turn ends.
    pub hooks: Option<Arc<jeeves_hooks::Hooks>>,
}

#[derive(Default)]
pub struct Reasoning<'a> {
    pub delivery_request: Option<&'a str>,
    pub chat_pack: Option<&'a dyn jeeves_verification::capability::ChatProcedure>,
    pub scope: Option<&'a dyn jeeves_verification::capability::EvidenceScopeService>,
    pub local_quote_repair: Option<(&'a jeeves_tools::source_scope::LocalSources, &'a Resolved)>,
}

pub struct RoundResult {
    pub result: LoopResult,
    pub verification: Option<Result<(), &'static str>>,
}

impl crate::driver::RoundOutput for RoundResult {
    fn result(&self) -> &LoopResult {
        &self.result
    }
    fn research(&self) -> Option<Result<(), &'static str>> {
        self.verification
    }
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
    ) -> anyhow::Result<RoundResult> {
        let scope = match ctx.task_run_id.as_deref() {
            Some(run) => {
                let pool = self
                    .task_store
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("Missing evidence store"))?;
                match reasoning.scope {
                    Some(service) => {
                        service
                            .resolve(
                                pool,
                                run,
                                &settings.home,
                                registry,
                                self.resume.is_some(),
                                &self.message,
                            )
                            .await?
                    }
                    None => None,
                }
            }
            None => None,
        };
        let mut projection: Option<Box<dyn jeeves_verification::capability::BoundSession>> = None;
        let mut bound_registry = None;
        if let Some(scope) = scope {
            self.system_prefix = None;
            self.history.clear();
            if let Some(system) = scope.system_override {
                self.system = system;
            }
            if let Some(msg) = scope.message_override
                && self.resume.is_none()
            {
                self.message = msg;
            }
            if let Some(reg) = scope.registry {
                bound_registry = Some(reg);
            }
            projection = scope.session;
        } else if let Some(pack) = reasoning.chat_pack {
            let session = pack.open().await?;
            self.system_prefix = None;
            self.history.clear();
            self.system = session.rules().to_owned();
            bound_registry = Some(session.restrict(registry.clone()));
            projection = Some(session);
        }
        let registry = bound_registry.as_ref().unwrap_or(registry);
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
        let context_budget = budget_tokens(model, settings, self.context_factor)
            .saturating_sub(
                jeeves_provider::tokens::estimate_text(&self.system)
                    + self
                        .system_prefix
                        .as_deref()
                        .map(jeeves_provider::tokens::estimate_text)
                        .unwrap_or(0)
                    + jeeves_provider::tokens::estimate_tools(&registry.schemas()),
            )
            .max(1024);
        let revisions = match &ctx.task_run_id {
            Some(run) => Some(revision_reader(
                self.task_store
                    .ok_or_else(|| anyhow::anyhow!("A task round requires its operation ledger"))?,
                run.clone(),
            )),
            None => None,
        };
        let delivery = reasoning.delivery_request.and_then(|request| {
            let root = registry.verification_root(&ctx)?.to_owned();
            let format = Arc::new(
                jeeves_verification::delivery_format::DeliveryFormat::from_request(request)?,
            );
            let check = jeeves_loop::DeliveryCheck::new(root.clone(), move || {
                let format = format.clone();
                let root = root.clone();
                Box::pin(async move {
                    tokio::task::spawn_blocking(move || format.inspect(&root))
                        .await
                        .map_err(|_| "Workspace delivery check was interrupted".to_string())?
                })
            });
            Some(check)
        });
        let stop = jeeves_hooks::stop_hook(self.hooks.as_ref(), &ctx);
        let turn = jeeves_loop::Turn {
            revisions,
            system_prefix: self.system_prefix,
            client: model.client.as_ref(),
            model: &model.model,
            system: self.system,
            history: self.history,
            user_message: self.message,
            user_images: self.images,
            operations: registry.bind(ctx),
            run_limits: self.limits,
            context_budget: Some(context_budget),
            context_window: Some(settings.context_window.unwrap_or(model.context_window())),
            max_tokens: output_ceiling,
            token_budget: usize::try_from(settings.turn_token_budget)
                .ok()
                .filter(|n| *n > 0),
            tool_result_budget: jeeves_loop::budget::tool_result_budget(settings),
            observer: self.observer,
            on_text: self.on_text,
            interrupt: self.interrupt,
            checkpoint: self.checkpoint,
            steering: self.steering,
            resume: self.resume,
        };
        let mut quote_check = reasoning.local_quote_repair.and_then(|(sources, repair)| {
            crate::scoped_quotes::QuoteCheck::new(
                sources,
                repair,
                registry,
                output_ceiling,
                settings.context_window,
                turn.user_message.clone(),
            )
        });
        let mut result = jeeves_loop::run_observed(
            turn,
            projection.is_some(),
            quote_check
                .as_mut()
                .map(|check| check as &mut dyn jeeves_loop::ResponseCheck),
            self.completion_check,
            delivery,
            stop,
        )
        .await?;
        let mut verification = None;
        if let Some(session) = projection {
            let (mut report, complete) = session.render().await;
            if result.interrupted {
                report.clear();
            } else if result.stop_detail.is_some() {
                report.push_str(
                    "\n\nThe research run stopped early; the excerpts above are all it recorded.",
                );
            }
            result.reply = report;
            verification = Some(
                if complete && !result.interrupted && result.stop_detail.is_none() {
                    Ok(())
                } else {
                    Err(session.incomplete_reason())
                },
            );
        }
        Ok(RoundResult {
            result,
            verification,
        })
    }
}

fn revision_reader(pool: sqlx::SqlitePool, run: String) -> jeeves_loop::RevisionReader {
    Arc::new(move || {
        let pool = pool.clone();
        let run = run.clone();
        Box::pin(async move { jeeves_state::amendments::list(&pool, &run).await })
    })
}
