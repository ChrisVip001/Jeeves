//! The seam the registry fires lifecycle hooks through around every tool call.
//!
//! The registry knows only this trait; `jeeves-hooks` implements it, so the hook engine can
//! depend on the tool layer and not the other way round.

use std::future::Future;
use std::pin::Pin;

use serde_json::Value;

use crate::ToolCtx;

pub type HookFut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// What the hooks decided before a call, once its arguments matched the schema.
#[derive(Debug, Default)]
pub struct BeforeCall {
    /// Refuse the call with this reason; the handler does not run.
    pub blocked: Option<String>,
    /// Run with these arguments instead. The registry validates them against the schema again.
    pub input: Option<Value>,
    /// Lines for the model, carried until the call's result is known.
    pub notes: Vec<String>,
}

pub trait ToolHooks: std::any::Any + Send + Sync {
    /// `PreToolUse`, after schema validation and before approval.
    fn before_call<'a>(
        &'a self,
        ctx: &'a ToolCtx,
        tool: &'a str,
        input: &'a Value,
    ) -> HookFut<'a, BeforeCall>;

    /// `PostToolUse` / `PostToolUseFailure`. Returns the text to append to the result, built
    /// from `notes` and what these hooks add; `None` leaves the result as it is.
    fn after_call<'a>(
        &'a self,
        ctx: &'a ToolCtx,
        tool: &'a str,
        input: &'a Value,
        result: Result<&'a str, &'a str>,
        notes: Vec<String>,
    ) -> HookFut<'a, Option<String>>;
}
