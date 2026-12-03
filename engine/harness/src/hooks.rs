//! Fires the owner's lifecycle hooks (`jeeves-hooks`) at the harness's turn boundaries.
//!
//! The tool events fire inside `ToolRegistry::execute_result`; this module covers the rest:
//! `UserPromptSubmit` before a fresh turn routes, `Stop` / `SubagentStop` when a loop wants
//! to end, and `SubagentStart` before a delegated child runs. The hooks live on the registry,
//! so every view of it (a turn's table, a subagent's) fires the same set.

use jeeves_tools::{ToolCtx, ToolRegistry, hook_scope};

/// The loop's Stop hook for this turn, or `None` when no Stop/SubagentStop handler exists.
pub fn stop_hook(registry: &ToolRegistry, ctx: &ToolCtx) -> Option<jeeves_loop::StopHook> {
    let hooks = registry.hooks()?.clone();
    let event = if hook_scope(ctx).agent_id.is_some() {
        jeeves_hooks::Event::SubagentStop
    } else {
        jeeves_hooks::Event::Stop
    };
    if !hooks.wants(event) {
        return None;
    }
    let ctx = ctx.clone();
    Some(std::sync::Arc::new(
        move |reply: String, continued: bool| {
            let hooks = hooks.clone();
            let ctx = ctx.clone();
            Box::pin(async move {
                hooks
                    .stop(&hook_scope(&ctx), &reply, continued)
                    .await
                    .blocked()
            })
        },
    ))
}

/// What `UserPromptSubmit` decided about one owner message.
pub enum PromptVerdict {
    Proceed { context: Option<String> },
    Blocked(String),
}

pub async fn user_prompt_submit(
    registry: &ToolRegistry,
    session_id: &str,
    cwd: Option<&std::path::Path>,
    prompt: &str,
) -> PromptVerdict {
    let Some(hooks) = registry.hooks() else {
        return PromptVerdict::Proceed { context: None };
    };
    let scope = jeeves_hooks::Scope {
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
    let Some(hooks) = registry.hooks() else {
        return task;
    };
    let outcome = hooks
        .subagent_start(&hook_scope(parent), agent_id, &task)
        .await;
    with_context(&task, outcome.context().as_deref())
}
