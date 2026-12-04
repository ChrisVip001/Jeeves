use crate::Server;
use jeeves_config::Settings;
use jeeves_exec_autonomous::turn_execution::TurnExecutionHost;
use jeeves_model::{Resolved, catalog::Catalog};
use jeeves_protocol::{
    ContextUsage, ErrorObject, RequestId, TurnStartParams, TurnStartedNotification,
};
use jeeves_runtime::events::EventOutlet;
use jeeves_runtime::{
    task_host::TaskServiceHost,
    turn_host::{BoxFuture, LiveTurn, ResumeHost, TurnHost},
};
use jeeves_state::CheckpointRow;
use jeeves_tools::{
    ActivationSet, Tool, ToolCtx, ToolRegistry, approval::ApprovalBroker, notify::Notifier,
};
use jeeves_verify::capability::{ChatProcedure, EvidenceScopeService};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

impl TurnHost for Server {
    fn clone_host(&self) -> Box<dyn TurnHost> {
        Box::new(self.clone())
    }

    fn queue(&self) -> &jeeves_state::Queue {
        &self.engine.queue
    }

    fn ledger(&self) -> &jeeves_state::Ledger {
        &self.engine.ledger
    }

    fn catalog(&self) -> &Arc<Catalog> {
        &self.host.catalog
    }

    fn resolved(&self) -> Option<Resolved> {
        Server::resolved(self)
    }

    fn notifier(&self) -> Option<Arc<dyn Notifier>> {
        self.host.notifier.clone()
    }

    fn is_main_session(&self, session_id: &str) -> bool {
        session_id == self.host.extension.main_session_id()
    }

    fn active_profile(&self) -> Option<String> {
        self.host.models.read().expect("models lock").active.clone()
    }

    fn resolve_profile(&self, id: &str) -> Result<Resolved, String> {
        self.resolved_profile(id).map_err(|error| error.to_string())
    }

    fn fallback_targets(&self, primary: &Resolved) -> Vec<(String, Resolved, bool)> {
        Server::fallback_targets(self, primary)
    }

    fn resolved_for_turn<'a>(
        &'a self,
        base: Resolved,
        classifier: &'a Resolved,
        message: &'a str,
        tier: Option<&'a str>,
    ) -> BoxFuture<'a, (Resolved, Option<String>, Option<String>)> {
        Box::pin(Server::resolved_for_turn(
            self, base, classifier, message, tier,
        ))
    }

    fn resolved_for_line(
        &self,
        base: Resolved,
        line: &str,
    ) -> (Resolved, Option<String>, Option<String>) {
        Server::resolved_for_line(self, base, line)
    }

    fn todo_render(&self, session_id: &str) -> Option<String> {
        self.sessions
            .todo
            .read(session_id)
            .map(|list| list.render())
    }

    fn set_context_usage(&self, session_id: &str, usage: ContextUsage) {
        if let Ok(mut map) = self.sessions.context_usage.lock() {
            map.insert(session_id.to_string(), usage);
        }
    }

    fn activation_set(&self, session_id: &str) -> ActivationSet {
        self.activation_set(session_id)
    }

    fn permission_note(&self, session_id: &str) -> String {
        self.permission_note(session_id).to_string()
    }

    fn session_approval(
        &self,
        session_id: &str,
        turn_id: &str,
        sink: &dyn EventOutlet,
    ) -> Option<Arc<dyn ApprovalBroker>> {
        self.session_approval(session_id, turn_id, sink)
    }

    fn tool_ctx(
        &self,
        session_id: &str,
        cwd: Option<PathBuf>,
        approval: Option<Arc<dyn ApprovalBroker>>,
    ) -> ToolCtx {
        self.tool_ctx(session_id, cwd, approval)
    }

    fn turn_tool_ctx(
        &self,
        session_id: &str,
        cwd: Option<PathBuf>,
        approval: Option<Arc<dyn ApprovalBroker>>,
    ) -> ToolCtx {
        self.turn_tool_ctx(session_id, cwd, approval)
    }

    fn install_edit_checks(&self, ctx: &mut ToolCtx) {
        ctx.edit_checks = Some(Arc::new(crate::edit_check_host::HostEditChecks(
            self.clone(),
            ctx.clone(),
        )));
    }

    fn current_tools(&self, session_id: &str) -> ToolRegistry {
        let settings: Settings = self.settings();
        let tools = crate::connector_settings::apply(
            &settings.home,
            &self.host.mcp.apply(&self.host.tools),
        );
        match self.host.permissions.snapshot(session_id) {
            Ok(None | Some((jeeves_protocol::PermissionMode::FullAccess, _))) => tools,
            _ => tools.without(jeeves_tools::subagent::NAME),
        }
    }

    fn mcp_refresh<'a>(
        &'a self,
        home: &'a Path,
    ) -> BoxFuture<'a, Option<(Vec<String>, Vec<String>)>> {
        if !self.settings().permits_network() {
            return Box::pin(async { None });
        }
        Box::pin(self.host.mcp.refresh(home))
    }

    fn register_chat_tools(
        &self,
        tools: &mut ToolRegistry,
        _turn_id: &str,
        _message: &str,
        main_chat: bool,
        _channel_chat: bool,
        interaction_tool: Option<&Tool>,
    ) {
        if !main_chat || interaction_tool.is_none() {
            return;
        }
        self.host
            .extension
            .prepare_main_chat_tools(self, tools, _turn_id, _message, _channel_chat);
        if let Some(tool) = interaction_tool.cloned() {
            tools.register_exclusive(tool);
        }
    }

    fn dispatch_projection<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, String> {
        Box::pin(crate::task::dispatch::projection(self, session_id))
    }

    fn binding_load<'a>(
        &'a self,
        run: Option<&'a str>,
    ) -> BoxFuture<'a, anyhow::Result<Option<String>>> {
        Box::pin(crate::run_route::load_json(self, run))
    }

    fn binding_resolve(&self, json: &str, active: &Resolved) -> anyhow::Result<Resolved> {
        crate::run_route::resolve_json(self, json, active)
    }

    fn binding_capture(
        &self,
        primary: &Resolved,
        profile: Option<String>,
    ) -> anyhow::Result<String> {
        crate::run_route::capture_json(self, primary, profile)
    }

    fn binding_store<'a>(
        &'a self,
        run: &'a str,
        bytes: &'a str,
    ) -> BoxFuture<'a, anyhow::Result<bool>> {
        Box::pin(crate::run_route::store_json(self, run, bytes))
    }

    fn binding_backups<'a>(
        &'a self,
        run: Option<&'a str>,
        primary: &'a Resolved,
    ) -> BoxFuture<'a, anyhow::Result<Vec<(String, Resolved, bool)>>> {
        Box::pin(crate::run_route::backups(self, run, primary))
    }

    fn record_workspace(&self, path: &Path) {
        let home = self.home();
        jeeves_config::workspaces::record_workspace(&home, &path.display().to_string());
    }

    fn clean_tier(&self, tier: Option<&str>) -> Result<Option<String>, ErrorObject> {
        crate::route::clean_tier(tier)
    }

    fn delivery_target(&self) -> Option<String> {
        self.host
            .notifier
            .as_ref()
            .and_then(|notifier| notifier.delivery_target())
    }

    fn memory_worker_exists(&self) -> bool {
        self.host.memory_worker.is_some()
    }

    fn memory_worker_take_pending(&self) -> usize {
        self.host
            .memory_worker
            .as_ref()
            .map(|worker| worker.take_pending() as usize)
            .unwrap_or(0)
    }

    fn memory_worker_wake(&self) {
        if let Some(worker) = self.host.memory_worker.as_ref() {
            worker.wake();
        }
    }

    fn binding_pin<'a>(
        &'a self,
        run: &'a str,
        primary: &'a Resolved,
        profile: Option<String>,
    ) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(crate::run_route::pin(self, run, primary, profile))
    }

    fn receipt_started<'a>(
        &'a self,
        sink: &'a dyn EventOutlet,
        notification: TurnStartedNotification,
    ) -> BoxFuture<'a, Result<(), ErrorObject>> {
        self.host
            .extension
            .interaction_started(self, sink, notification)
    }

    fn started_tasks<'a>(
        &'a self,
        session_id: &'a str,
        turn_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<String>, ErrorObject>> {
        self.host
            .extension
            .interaction_started_tasks(self, session_id, turn_id)
    }

    fn record_boundary<'a>(
        &'a self,
        turn_id: &'a str,
        run_id: &'a str,
        digest: &'a str,
    ) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            crate::task::git_checkpoint::record_boundary(self, turn_id, run_id, digest)
                .await
                .map_err(|error| error.to_string())
        })
    }

    fn arm_wait(&self, sink: &dyn EventOutlet, wake: jeeves_runtime::waits::Wake) {
        crate::task::waits::arm(self.clone(), sink.clone_box(), wake);
    }

    fn trace(&self, value: serde_json::Value) {
        jeeves_workspace::trace::record_turn(&self.home(), &value);
    }

    fn completion_flush<'a>(&'a self) -> BoxFuture<'a, ()> {
        self.host.extension.flush_completions(self)
    }

    fn begin_turn(
        &self,
        turn_id: &str,
        session_id: &str,
    ) -> Result<LiveTurn, jeeves_kernel::AdmissionError> {
        self.begin_turn(turn_id, session_id)
    }

    fn reserve_durable_turn<'a>(
        &'a self,
        turn_id: &'a str,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<LiveTurn, jeeves_kernel::AdmissionError>> {
        Box::pin(Server::reserve_durable_turn(self, turn_id, session_id))
    }

    fn home_capacity<'a>(&'a self) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(Server::home_capacity(self))
    }

    fn finish_turn(&self, turn_id: &str) {
        self.finish_turn(turn_id);
    }

    fn steering_of(
        &self,
        turn_id: &str,
    ) -> Option<std::sync::Arc<std::sync::Mutex<jeeves_loop::Steering>>> {
        self.steering_of(turn_id)
    }

    fn take_suspending(&self, turn_id: &str) -> bool {
        self.take_suspending(turn_id)
    }

    fn run_turn<'a>(
        &'a self,
        params: TurnStartParams,
        id: RequestId,
        sink: &'a dyn EventOutlet,
    ) -> BoxFuture<'a, Result<(), ErrorObject>> {
        Box::pin(crate::turn::run_turn(self, params, id, sink))
    }

    fn submit_main<'a>(
        &'a self,
        params: TurnStartParams,
        id: RequestId,
        sink: &'a dyn EventOutlet,
    ) -> BoxFuture<'a, Result<(), ErrorObject>> {
        self.host.extension.submit_main(self, params, id, sink)
    }

    fn queue_complete<'a>(&'a self, id: i64) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            self.engine
                .queue
                .complete(id)
                .await
                .map_err(|e| e.to_string())
        })
    }

    fn queue_release<'a>(&'a self, id: i64) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            self.engine
                .queue
                .release(id)
                .await
                .map_err(|e| e.to_string())
        })
    }

    fn append_queue_failure<'a>(
        &'a self,
        message: &'a str,
        note: &'a str,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            self.engine
                .chat
                .append_exchange_for(message, note, session_id, "app-server", None, None)
                .await
                .map_err(|e| e.to_string())
        })
    }
}

impl TurnExecutionHost for Server {
    fn pack_context(&self, message: &str) -> jeeves_config::profile::PackContext {
        self.host
            .packs
            .context(self.settings().behavior.as_ref(), message)
    }

    fn restrict_pack_tools(&self, mut tools: ToolRegistry, message: &str) -> ToolRegistry {
        for name in self
            .host
            .packs
            .excluded_tools(self.settings().behavior.as_ref(), Some(message))
        {
            tools = tools.without(&name);
        }
        tools
    }
    fn runtime(&self) -> &jeeves_runtime::runtime_engine::RuntimeEngine {
        &self.engine.runtime
    }
    fn conversation_mode(
        &self,
    ) -> Result<&dyn jeeves_runtime::mode::ExecutionMode, jeeves_protocol::ErrorObject> {
        Ok(&jeeves_exec_autonomous::policy::Conversation)
    }
    fn completion_check(&self, cwd: std::path::PathBuf) -> Option<jeeves_loop::CompletionCheck> {
        self.host.acceptance_peer.as_ref().map(|peer| peer(cwd))
    }

    fn hooks(&self) -> Option<Arc<jeeves_hooks::Hooks>> {
        Some(self.host.hooks.clone())
    }

    fn evidence_only<'a>(
        &'a self,
        run_id: &'a str,
        home: &'a std::path::Path,
        tools: &'a ToolRegistry,
    ) -> BoxFuture<'a, Result<bool, ErrorObject>> {
        self.host
            .extension
            .resolve_evidence_scope(self, run_id, home, tools)
    }

    fn chat_pack(&self, home: &std::path::Path, message: &str) -> Option<Arc<dyn ChatProcedure>> {
        let settings = self.settings();
        crate::server::runtime::PACKS
            .iter()
            .filter(|pack| {
                self.host
                    .packs
                    .recognizes_command(pack.id(), settings.behavior.as_ref(), message)
            })
            .find_map(|pack| pack.chat(home, message))
    }

    fn research_scope(&self) -> Option<&dyn EvidenceScopeService> {
        if !self.settings().has_capability("deep-research") {
            return None;
        }
        self.host.extension.research_scope()
    }

    fn source_check(&self) -> Option<jeeves_verify::verify::SourceCheckFn> {
        self.settings()
            .has_capability("deep-research")
            .then(|| self.host.extension.source_check())
            .flatten()
    }
}

impl ResumeHost for Server {
    fn evidence_receipts<'a>(
        &'a self,
        row: &'a CheckpointRow,
    ) -> BoxFuture<'a, anyhow::Result<std::collections::BTreeMap<String, String>>> {
        Box::pin(async move {
            let mut receipts = std::collections::BTreeMap::new();
            if row.run_id.is_none()
                && row.status == "open"
                && row.start_input_json.is_none()
                && let Ok(messages) =
                    serde_json::from_str::<Vec<jeeves_model::Message>>(&row.messages_json)
            {
                for (id, (tool, input)) in jeeves_runtime::recovery::pending_tools(&messages)
                    .map_err(anyhow::Error::msg)?
                {
                    if tool == self.host.extension.task_tool_name()
                        && let Some(receipt) = self
                            .host
                            .extension
                            .handoff_committed_result(self, row, id, input.clone())
                            .await?
                    {
                        receipts.insert(id.to_string(), receipt);
                    }
                }
            }
            Ok(receipts)
        })
    }

    fn browser_hold<'a>(&'a self, task_id: &'a str) -> BoxFuture<'a, anyhow::Result<bool>> {
        Box::pin(crate::hosts::browser::is_held(&self.engine.pool, task_id))
    }

    fn document_kick(&self, sink: &dyn EventOutlet, id: &str) {
        self.host.extension.document_kick(self, sink, id);
    }

    fn schedule_resume(&self, sink: &dyn EventOutlet, row: CheckpointRow) {
        crate::resume::schedule_resume(self, sink, row);
    }
}

impl TaskServiceHost for Server {
    fn task_source<'a>(
        &'a self,
        task_id: &'a str,
    ) -> BoxFuture<'a, Option<jeeves_protocol::InteractionSource>> {
        Box::pin(async move {
            jeeves_state::task_sources::get(&self.engine.pool, task_id)
                .await
                .ok()
                .flatten()
                .map(|source| jeeves_protocol::InteractionSource {
                    channel: source.channel,
                    account_id: source.account_id,
                    chat_id: source.chat_id,
                    message_id: source.message_id,
                    sender_id: source.sender_id,
                })
        })
    }

    fn task_dispatch<'a>(
        &'a self,
        task_id: &'a str,
    ) -> BoxFuture<'a, Option<jeeves_state::dispatch::DispatchRow>> {
        Box::pin(async move {
            jeeves_state::dispatch::TaskDispatch::new(self.engine.pool.clone())
                .get(task_id)
                .await
                .ok()
                .flatten()
        })
    }

    fn task_external_wait_view<'a>(
        &'a self,
        task_id: &'a str,
    ) -> BoxFuture<'a, Option<jeeves_protocol::TaskInputView>> {
        Box::pin(async move {
            jeeves_state::external_waits::ExternalWaits::new(self.engine.pool.clone())
                .get(task_id)
                .await
                .ok()
                .flatten()
                .map(jeeves_runtime::task_inputs::view)
        })
    }

    fn task_unresolved_dependencies<'a>(
        &'a self,
        task_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<String>, String>> {
        Box::pin(async move {
            jeeves_state::dispatch::TaskDispatch::new(self.engine.pool.clone())
                .unresolved_dependencies(task_id)
                .await
                .map_err(|error| error.to_string())
        })
    }

    fn completion_approval_decisions(
        &self,
        rows: Option<Vec<jeeves_state::completions::ReceiptApproval>>,
    ) -> Option<Vec<jeeves_protocol::ReceiptApproval>> {
        self.host.extension.approval_decisions(rows)
    }
}
