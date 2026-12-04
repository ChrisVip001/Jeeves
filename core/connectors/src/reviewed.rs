//! A product-selected graph over a frozen external action.
use anyhow::Result;
use jeeves_kernel::{domain::CheckpointEnvelope, strategy::StrategyDecision};
use serde_json::Value;

pub struct EffectStep<'a> {
    pub home: &'a std::path::Path,
    pub effect: &'static str,
    pub id: &'a str,
    pub envelope: &'a Value,
    pub checkpoint: Option<&'a CheckpointEnvelope>,
    pub approved: Option<String>,
}

pub type EffectProgress<'a> = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<(String, StrategyDecision)>> + Send + 'a>,
>;
pub type EffectPlanner = for<'a> fn(EffectStep<'a>) -> EffectProgress<'a>;

pub async fn action(
    ctx: &jeeves_tool_api::ToolCtx,
    account: &str,
    envelope: &Value,
) -> Result<jeeves_state::external_actions::ExternalAction> {
    use jeeves_state::external_actions::ExternalAction;
    let bytes = envelope.to_string();
    let (action, _) = match ctx.task_run_id.as_deref() {
        Some(run) => ExternalAction::queue(ctx.chat.pool(), run, account, &bytes).await?,
        None => {
            let fresh = format!(
                "{}-{}",
                chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default(),
                std::process::id()
            );
            ExternalAction::standalone(
                ctx.chat.pool(),
                &ctx.session_id,
                ctx.invocation_id.as_deref().unwrap_or(&fresh),
                account,
                &bytes,
            )
            .await?
        }
    };
    Ok(action)
}
