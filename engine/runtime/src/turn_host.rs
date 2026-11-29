//! Host capabilities shared by the workbench and independent turn engines.
//!
//! Engine crates never receive a concrete host. Product-specific seams — model routing,
//! approvals, interaction receipts and task notifications — cross this trait.

use crate::events::EventSink;
use crate::task_host::TaskHost;
use crate::turn_context::TurnStores;
use crate::turn_settlement::SettlementHost;
use jeeves_protocol::ContextUsage;
use jeeves_provider::{Resolved, catalog::Catalog};
use jeeves_tools::{
    ActivationSet, Tool, ToolCtx, ToolRegistry, approval::ApprovalBroker, notify::Notifier,
};
use std::{
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::Arc,
};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Every turn host supplies these narrow capabilities. Defaults keep headless hosts small.
pub trait TurnHost: TaskHost + SettlementHost + TurnStores + Send + Sync + 'static {
    fn catalog(&self) -> &Arc<Catalog>;
    fn notifier(&self) -> Option<Arc<dyn Notifier>>;

    fn is_main_session(&self, session_id: &str) -> bool;
    fn task_tool_name(&self) -> &'static str;

    fn active_profile(&self) -> Option<String>;
    fn resolve_profile(&self, id: &str) -> Result<Resolved, String>;
    fn fallback_targets(&self, primary: &Resolved) -> Vec<(String, Resolved, bool)>;
    fn resolved_for_turn<'a>(
        &'a self,
        base: Resolved,
        classifier: &'a Resolved,
        message: &'a str,
        tier: Option<&'a str>,
    ) -> BoxFuture<'a, (Resolved, Option<String>, Option<String>)>;
    fn resolved_for_line(
        &self,
        base: Resolved,
        line: &str,
    ) -> (Resolved, Option<String>, Option<String>);

    fn todo_render(&self, session_id: &str) -> Option<String>;
    fn set_context_usage(&self, session_id: &str, usage: ContextUsage);

    fn activation_set(&self, session_id: &str) -> ActivationSet;
    fn permission_note(&self, session_id: &str) -> String;
    fn session_approval(
        &self,
        session_id: &str,
        turn_id: &str,
        sink: &EventSink,
    ) -> Option<Arc<dyn ApprovalBroker>>;
    fn tool_ctx(
        &self,
        session_id: &str,
        cwd: Option<PathBuf>,
        approval: Option<Arc<dyn ApprovalBroker>>,
    ) -> ToolCtx;
    fn turn_tool_ctx(
        &self,
        session_id: &str,
        cwd: Option<PathBuf>,
        approval: Option<Arc<dyn ApprovalBroker>>,
    ) -> ToolCtx;
    fn install_edit_checks(&self, ctx: &mut ToolCtx);
    fn current_tools(&self) -> ToolRegistry;
    fn mcp_refresh<'a>(
        &'a self,
        home: &'a Path,
    ) -> BoxFuture<'a, Option<(Vec<String>, Vec<String>)>>;
    fn register_chat_tools(
        &self,
        tools: &mut ToolRegistry,
        turn_id: &str,
        message: &str,
        main_chat: bool,
        channel_chat: bool,
        interaction_tool: Option<&Tool>,
    );

    fn dispatch_projection<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, String>;

    fn binding_load<'a>(
        &'a self,
        run: Option<&'a str>,
    ) -> BoxFuture<'a, anyhow::Result<Option<String>>>;
    fn binding_resolve(&self, json: &str, active: &Resolved) -> anyhow::Result<Resolved>;
    fn binding_capture(
        &self,
        primary: &Resolved,
        profile: Option<String>,
    ) -> anyhow::Result<String>;
    fn binding_store<'a>(
        &'a self,
        run: &'a str,
        bytes: &'a str,
    ) -> BoxFuture<'a, anyhow::Result<bool>>;
    fn binding_backups<'a>(
        &'a self,
        run: Option<&'a str>,
        primary: &'a Resolved,
    ) -> BoxFuture<'a, anyhow::Result<Vec<(String, Resolved, bool)>>>;

    fn record_workspace(&self, path: &Path);
}
