//! The browser seam: tools own schemas, the host owns the browser.
use crate::{BoxFut, ToolCtx};
use serde_json::Value;
use std::sync::Arc;
pub enum BrowserToolCall {
    Observe,
    Act(jeeves_protocol::BrowserActInput),
    Batch(Vec<jeeves_protocol::BrowserActInput>),
}
pub trait BrowserHost: Send + Sync {
    fn observe(self: Arc<Self>, ctx: ToolCtx) -> BoxFut;
    fn act(self: Arc<Self>, ctx: ToolCtx, input: Value) -> BoxFut;
    fn batch(self: Arc<Self>, ctx: ToolCtx, input: Value) -> BoxFut;
}
