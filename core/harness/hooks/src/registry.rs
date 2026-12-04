//! The tool events, as the registry fires them through `jeeves_tool_api::hooks::ToolHooks`.
//!
//! `PreToolUse` runs after schema validation and before approval; `PostToolUse` /
//! `PostToolUseFailure` after the handler. What hooks add lands at the end of the tool result
//! inside `<hook-context>`, so the model can tell it from the tool's own text.

use serde_json::Value;

use jeeves_tool_api::ToolCtx;
use jeeves_tool_api::hooks::{BeforeCall, HookFut, ToolHooks};

use crate::events::Scope;
use crate::run::Hooks;

/// Where a tool call happened, as lifecycle hooks see it.
pub fn scope_of(ctx: &ToolCtx) -> Scope<'_> {
    Scope {
        session_id: &ctx.session_id,
        cwd: ctx.worktree.as_deref().or(ctx.cwd.as_deref()),
        task_run_id: ctx.task_run_id.as_deref(),
        invocation_id: ctx.invocation_id.as_deref(),
        agent_id: ctx
            .session_id
            .starts_with(jeeves_tool_api::names::SUBAGENT_SESSION_PREFIX)
            .then_some(ctx.session_id.as_str()),
    }
}

impl ToolHooks for Hooks {
    fn before_call<'a>(
        &'a self,
        ctx: &'a ToolCtx,
        tool: &'a str,
        input: &'a Value,
    ) -> HookFut<'a, BeforeCall> {
        Box::pin(async move {
            let decided = self.pre_tool_use(&scope_of(ctx), tool, input).await;
            BeforeCall {
                blocked: decided.blocked(),
                notes: decided.context().into_iter().collect(),
                input: decided.input,
            }
        })
    }

    fn after_call<'a>(
        &'a self,
        ctx: &'a ToolCtx,
        tool: &'a str,
        input: &'a Value,
        result: Result<&'a str, &'a str>,
        mut notes: Vec<String>,
    ) -> HookFut<'a, Option<String>> {
        Box::pin(async move {
            let decided = self
                .post_tool_use(&scope_of(ctx), tool, input, result)
                .await;
            if let Some(reason) = decided.blocked() {
                notes.push(format!("A lifecycle hook flagged this result: {reason}"));
            }
            notes.extend(decided.context());
            (!notes.is_empty())
                .then(|| format!("\n\n<hook-context>\n{}\n</hook-context>", notes.join("\n")))
        })
    }
}
