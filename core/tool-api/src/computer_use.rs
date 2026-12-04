//! The desktop-window seam: tools own schemas, the Runtime owns the window.
use crate::{BoxFut, ToolCtx};
use serde_json::Value;
use std::sync::Arc;

pub trait ComputerUseHost: Send + Sync {
    fn observe(self: Arc<Self>, ctx: ToolCtx) -> BoxFut;
    fn act(self: Arc<Self>, ctx: ToolCtx, input: Value) -> BoxFut;
}
