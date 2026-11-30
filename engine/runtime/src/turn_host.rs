//! Host capabilities shared by the workbench and independent turn engines.
//!
//! Engine crates never receive a concrete host. Product-specific seams — model routing,
//! approvals, interaction receipts and task notifications — cross this trait.
use crate::events::EventOutlet;

use crate::task_host::TaskHost;
use crate::turn_context::TurnStores;
use crate::turn_settlement::SettlementHost;
use jeeves_protocol::{
    ContextUsage, ErrorObject, RequestId, TurnStartParams, TurnStartedNotification,
};
use jeeves_provider::{Resolved, catalog::Catalog};
use jeeves_state::{CheckpointRow, Ledger, Queue};
use jeeves_tools::{
    ActivationSet, Tool, ToolCtx, ToolRegistry, approval::ApprovalBroker, notify::Notifier,
};
use std::collections::BTreeMap;
use std::{
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, Mutex},
};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
pub type LiveTurn = (
    Arc<jeeves_loop::Interrupt>,
    Arc<Mutex<jeeves_loop::Steering>>,
);

/// Every turn host supplies these narrow capabilities. Defaults keep headless hosts small.
pub trait TurnHost: TaskHost + SettlementHost + TurnStores + Send + Sync + 'static {
    fn clone_host(&self) -> Box<dyn TurnHost>;
    fn queue(&self) -> &Queue;
    fn ledger(&self) -> &Ledger;
    fn catalog(&self) -> &Arc<Catalog>;
    fn resolved(&self) -> Option<Resolved>;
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
        sink: &dyn EventOutlet,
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

    fn clean_tier(&self, tier: Option<&str>) -> Result<Option<String>, ErrorObject>;
    fn delivery_target(&self) -> Option<String>;
    fn memory_worker_exists(&self) -> bool;
    fn memory_worker_take_pending(&self) -> usize;
    fn memory_worker_wake(&self);
    fn binding_pin<'a>(
        &'a self,
        run: &'a str,
        primary: &'a Resolved,
        profile: Option<String>,
    ) -> BoxFuture<'a, anyhow::Result<()>>;

    fn receipt_started<'a>(
        &'a self,
        sink: &'a dyn EventOutlet,
        notification: TurnStartedNotification,
    ) -> BoxFuture<'a, Result<(), ErrorObject>>;
    fn started_tasks<'a>(
        &'a self,
        session_id: &'a str,
        turn_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<String>, ErrorObject>>;
    fn record_boundary<'a>(
        &'a self,
        turn_id: &'a str,
        run_id: &'a str,
        digest: &'a str,
    ) -> BoxFuture<'a, Result<(), String>>;
    fn arm_wait(&self, sink: &dyn EventOutlet, wake: crate::waits::Wake);
    fn trace(&self, value: serde_json::Value);
    fn completion_flush<'a>(&'a self) -> BoxFuture<'a, ()>;

    fn begin_turn(
        &self,
        turn_id: &str,
        session_id: &str,
    ) -> Result<LiveTurn, jeeves_engine::AdmissionError>;
    fn reserve_durable_turn<'a>(
        &'a self,
        turn_id: &'a str,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<LiveTurn, jeeves_engine::AdmissionError>>;
    fn home_capacity<'a>(&'a self) -> BoxFuture<'a, Result<(), String>>;
    fn finish_turn(&self, turn_id: &str);
    fn steering_of(&self, turn_id: &str) -> Option<Arc<Mutex<jeeves_loop::Steering>>>;
    fn take_suspending(&self, turn_id: &str) -> bool;

    fn run_turn<'a>(
        &'a self,
        params: TurnStartParams,
        id: RequestId,
        sink: &'a dyn EventOutlet,
    ) -> BoxFuture<'a, Result<(), ErrorObject>>;
    fn submit_main<'a>(
        &'a self,
        params: TurnStartParams,
        id: RequestId,
        sink: &'a dyn EventOutlet,
    ) -> BoxFuture<'a, Result<(), ErrorObject>>;
    fn queue_complete<'a>(&'a self, id: i64) -> BoxFuture<'a, Result<(), String>>;
    fn queue_release<'a>(&'a self, id: i64) -> BoxFuture<'a, Result<(), String>>;
    fn append_queue_failure<'a>(
        &'a self,
        message: &'a str,
        note: &'a str,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<(), String>>;
}

pub trait ResumeHost: TurnHost {
    fn evidence_receipts<'a>(
        &'a self,
        row: &'a CheckpointRow,
    ) -> BoxFuture<'a, anyhow::Result<BTreeMap<String, String>>>;
    fn browser_hold<'a>(&'a self, task_id: &'a str) -> BoxFuture<'a, anyhow::Result<bool>>;
    fn document_kick(&self, sink: &dyn EventOutlet, id: &str);
    fn schedule_resume(&self, sink: &dyn EventOutlet, row: CheckpointRow);
}
