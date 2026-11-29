use crate::{EventSink, Server};
use jeeves_capability::{ChatProcedure, EvidenceScopeService};
use jeeves_config::Settings;
use jeeves_harness::turn_execution::{ResearchLookup, TurnExecutionHost};
use jeeves_protocol::{ContextUsage, ErrorObject};
use jeeves_provider::{Resolved, catalog::Catalog};
use jeeves_runtime::turn_host::{BoxFuture, TurnHost};
use jeeves_tools::{
    ActivationSet, Tool, ToolCtx, ToolRegistry, approval::ApprovalBroker, notify::Notifier,
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

#[cfg(not(feature = "assistant"))]
use crate::headless as interaction;
#[cfg(feature = "assistant")]
use crate::interaction;

impl TurnHost for Server {
    fn catalog(&self) -> &Arc<Catalog> {
        &self.host.catalog
    }

    fn notifier(&self) -> Option<Arc<dyn Notifier>> {
        self.host.notifier.clone()
    }

    fn is_main_session(&self, session_id: &str) -> bool {
        session_id == interaction::MAIN_SESSION
    }

    fn task_tool_name(&self) -> &'static str {
        interaction::task_tool::NAME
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
        sink: &EventSink,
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

    fn current_tools(&self) -> ToolRegistry {
        let settings: Settings = self.settings();
        crate::connector_settings::apply(&settings.home, &self.host.mcp.apply(&self.host.tools))
    }

    fn mcp_refresh<'a>(
        &'a self,
        home: &'a Path,
    ) -> BoxFuture<'a, Option<(Vec<String>, Vec<String>)>> {
        Box::pin(self.host.mcp.refresh(home))
    }

    fn register_chat_tools(
        &self,
        tools: &mut ToolRegistry,
        turn_id: &str,
        message: &str,
        main_chat: bool,
        channel_chat: bool,
        interaction_tool: Option<&Tool>,
    ) {
        if !main_chat || interaction_tool.is_none() {
            return;
        }
        #[cfg(feature = "assistant")]
        if !channel_chat {
            *tools = tools
                .clone()
                .without("schedule_job")
                .without("recurring_work");
            tools.register_exclusive_with_effect(
                crate::responsibility::reviews::tool(
                    Box::new(self.clone()),
                    turn_id.to_string(),
                    message.to_string(),
                ),
                jeeves_tools::ToolEffect::Draft,
            );
        }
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
        let home = self.settings().home;
        jeeves_config::workspaces::record_workspace(&home, &path.display().to_string());
    }
}

impl TurnExecutionHost for Server {
    fn evidence_only<'a>(
        &'a self,
        run_id: &'a str,
        home: &'a std::path::Path,
        tools: &'a ToolRegistry,
    ) -> BoxFuture<'a, Result<bool, ErrorObject>> {
        Box::pin(async move {
            jeeves_research_pack::evidence_scope::resolve(&self.engine.pool, run_id, home, tools)
                .await
                .map(|review| review.is_some())
                .map_err(crate::rpc_error::internal)
        })
    }

    fn chat_pack(&self, home: &std::path::Path, message: &str) -> Option<Arc<dyn ChatProcedure>> {
        jeeves_research_pack::capability_pack::chat(home, message)
            .ok()
            .flatten()
            .map(|pack| Arc::new(pack) as Arc<dyn ChatProcedure>)
    }

    fn research_scope(&self) -> Option<&dyn EvidenceScopeService> {
        Some(&jeeves_research_pack::ResearchScopeService)
    }

    fn research_lookup(
        &self,
        enabled: bool,
        message: &str,
        date: chrono::NaiveDate,
        tools: &ToolRegistry,
    ) -> ResearchLookup {
        let policy = jeeves_research_pack::lookup::select(enabled, message, date, tools);
        ResearchLookup {
            preflight: policy.preflight,
            prompt: policy.prompt.to_string(),
            answer: policy.answer,
        }
    }
}
