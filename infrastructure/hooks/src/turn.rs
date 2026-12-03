//! The events that fire outside a tool call, for the harness's turn boundaries.
//!
//! `UserPromptSubmit` before a fresh turn routes, `Stop` / `SubagentStop` when a loop wants to
//! end, and `SubagentStart` before a delegated child runs. The hooks live on the registry, so
//! every view of it (a turn's table, a subagent's) fires the same set.

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;

use jeeves_tools::{ToolCtx, ToolRegistry};

use crate::config::Event;
use crate::events::Scope;
use crate::registry::scope_of;
use crate::run::Hooks;

/// The loop's Stop hook: given the final answer and whether it already sent the model back
/// this turn, a reason to keep working, or `None` to let the turn end. The same shape as
/// `jeeves_loop::StopHook`, so the harness hands it over as it is.
pub type StopHook = Arc<dyn Fn(String, bool) -> StopHookFuture + Send + Sync>;
pub type StopHookFuture = Pin<Box<dyn Future<Output = Option<String>> + Send>>;

/// The hook engine installed on `registry`, if any.
pub fn installed(registry: &ToolRegistry) -> Option<Arc<Hooks>> {
    let hooks: Arc<dyn std::any::Any + Send + Sync> = registry.hooks()?.clone();
    hooks.downcast::<Hooks>().ok()
}

/// The Stop hook for this turn, or `None` when no Stop/SubagentStop handler exists.
pub fn stop_hook(registry: &ToolRegistry, ctx: &ToolCtx) -> Option<StopHook> {
    let hooks = installed(registry)?;
    let event = if scope_of(ctx).agent_id.is_some() {
        Event::SubagentStop
    } else {
        Event::Stop
    };
    if !hooks.wants(event) {
        return None;
    }
    let ctx = ctx.clone();
    Some(Arc::new(move |reply: String, continued: bool| {
        let hooks = hooks.clone();
        let ctx = ctx.clone();
        Box::pin(async move {
            hooks
                .stop(&scope_of(&ctx), &reply, continued)
                .await
                .blocked()
        })
    }))
}

/// What `UserPromptSubmit` decided about one owner message.
pub enum PromptVerdict {
    Proceed { context: Option<String> },
    Blocked(String),
}

pub async fn user_prompt_submit(
    registry: &ToolRegistry,
    session_id: &str,
    cwd: Option<&Path>,
    prompt: &str,
) -> PromptVerdict {
    let Some(hooks) = installed(registry) else {
        return PromptVerdict::Proceed { context: None };
    };
    let scope = Scope {
        session_id,
        cwd,
        ..Default::default()
    };
    let outcome = hooks.user_prompt_submit(&scope, prompt).await;
    match outcome.blocked() {
        Some(reason) => PromptVerdict::Blocked(reason),
        None => PromptVerdict::Proceed {
            context: outcome.context(),
        },
    }
}

/// Prefix the context a hook added to a message, marked as the hook's and not the owner's.
pub fn with_context(message: &str, context: Option<&str>) -> String {
    match context {
        Some(context) => format!("<hook-context>\n{context}\n</hook-context>\n\n{message}"),
        None => message.to_owned(),
    }
}

/// `SubagentStart`: the context hooks add goes in front of the child's task.
pub async fn subagent_start(
    registry: &ToolRegistry,
    parent: &ToolCtx,
    agent_id: &str,
    task: String,
) -> String {
    let Some(hooks) = installed(registry) else {
        return task;
    };
    let outcome = hooks
        .subagent_start(&scope_of(parent), agent_id, &task)
        .await;
    with_context(&task, outcome.context().as_deref())
}
