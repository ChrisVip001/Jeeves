use jeeves_config::Settings;
pub use jeeves_runtime::tools::{Injections, enabled_tools, exec_policy, tool_ctx};
use jeeves_tools::ToolCtx;
use jeeves_tools::ToolRegistry;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crate::Server;
use jeeves_runtime::jobs::{self, ExecutionOwner};
use jeeves_state::lock;

impl Server {
    /// The environment handed to handlers when executing tools. **Constructed in exactly one place**
    /// (shared by turn and subagent) — adding a field can never miss a path.
    ///
    /// `approval` is this turn's approval channel: the subagent passes `None` (it must not block on a human).
    pub fn tool_ctx(
        &self,
        session_id: &str,
        cwd: Option<std::path::PathBuf>,
        approval: Option<Arc<dyn jeeves_tools::approval::ApprovalBroker>>,
    ) -> ToolCtx {
        let settings = self.settings();
        tool_ctx(
            &self.engine.facts,
            &self.engine.episodes,
            &self.engine.chat,
            &settings,
            Injections {
                session_id: session_id.to_string(),
                cwd,
                approval,
                jobs: self.host.jobs.clone(),
                computer_use: None,
            },
        )
    }

    /// Turn context with the desktop host injected. Only the two turn paths call this; a
    /// connector or a test that has no Arc<Server> uses `tool_ctx` and gets no desktop tools.
    pub fn turn_tool_ctx(
        &self,
        session_id: &str,
        cwd: Option<std::path::PathBuf>,
        approval: Option<Arc<dyn jeeves_tools::approval::ApprovalBroker>>,
    ) -> ToolCtx {
        let mut ctx = self.tool_ctx(session_id, cwd, approval);
        if self.settings().desktop_helper.is_some() {
            let host: Arc<dyn jeeves_tools::computer_use::ComputerUseHost> =
                Arc::new(crate::hosts::desktop::DesktopTools::new(
                    self.engine.pool.clone(),
                    self.host.browser.clone(),
                ));
            ctx.computer_use = Some(host);
        }
        ctx
    }
}

/// The built-in tool table, plus the two live cells the approval answer writes into.
///
/// Bundled instead of growing the return tuple: every new shared cell would otherwise add a
/// positional element at every call site, and a swapped pair of `Arc`s compiles happily.
pub struct BuiltinTools {
    pub browser: Arc<crate::hosts::browser::BrowserHost>,
    pub tools: ToolRegistry,
    pub jobs: Option<Arc<dyn jeeves_tools::jobs::JobRegistry>>,
    /// See `Server::exec_allow` — same `Arc` the exec policy holds.
    pub exec_allow: Arc<Mutex<Vec<String>>>,
    /// See `Server::exec_session_allow` — same `Arc` the exec policy holds.
    pub exec_session_allow: Arc<Mutex<Vec<String>>>,
    /// See `Server::write_approved_dirs` — same `Arc` the write policy holds.
    pub write_approved_dirs: Arc<Mutex<Vec<PathBuf>>>,
    /// The connected MCP servers, kept so an orderly shutdown can end their sessions.
    pub mcp: jeeves_mcp::McpClient,
}

/// Built-in tools, plus MCP tools configured in `<home>/mcp.json`.
///
#[cfg(test)]
pub(crate) fn personal_tools(primary: Option<jeeves_tools::Handler>) -> ToolRegistry {
    let mut tools = jeeves_tools::handlers::build_default_with_web(primary);
    jeeves_memory::tool::register(&mut tools);
    for pack in super::runtime::PACKS {
        pack.register(&mut tools, &Default::default());
    }
    tools
}

/// An unreachable MCP server only leaves a warning on stderr and Jeeves starts as usual —
/// a misconfigured server must not keep the whole assistant from starting (the same rule as
/// "a tool execution failure must not crash a turn"). Managed search connects lazily on a web
/// call, independently of mcp.json. Built-in tool table + background job
/// table (the job table is built alongside `run_command`; both share one exec policy, same return place).
pub async fn builtin_tools(
    settings: &Settings,
    pool: sqlx::SqlitePool,
    notifier: Option<Arc<dyn jeeves_runtime::notify::Notifier>>,
    execution_owner: Option<Arc<lock::DaemonLock>>,
) -> BuiltinTools {
    let browser = crate::hosts::browser::BrowserHost::new(
        pool.clone(),
        settings.home.clone(),
        settings.browser.clone(),
    )
    .await;
    let primary = (settings.search_mcp && settings.permits_network())
        .then(|| jeeves_mcp::search::handler(&settings.home));
    let search_enabled = primary.is_some();
    let mut tools = jeeves_tools::handlers::build_default_with_web(primary);
    jeeves_memory::tool::register(&mut tools);
    let mount = jeeves_runtime::capability::Mount {
        browser: (browser.available() && settings.permits_network()).then(|| browser.clone() as _),
        desktop: settings
            .desktop_helper
            .as_deref()
            .is_some_and(|p| p.is_absolute() && p.is_file()),
        connectors: settings.permits_network().then_some((
            settings.home.as_path(),
            crate::connector_settings::effect_plan,
        )),
    };
    for pack in super::runtime::PACKS {
        if settings.has_capability(pack.id()) {
            pack.register(&mut tools, &mount);
        }
    }
    if let Some(behavior) = &settings.behavior {
        jeeves_memory::tool::bind_learning(
            &mut tools,
            behavior.learning,
            settings.approval_timeout_secs,
        );
    }
    if mount.browser.is_some() && settings.has_capability("computer-use") {
        if settings.browser_view_only {
            tools.set_browser_view_only();
            eprintln!("(jeeves) browser is view-only; write actions are refused before approval");
        }
        eprintln!(
            "(jeeves) browser components ready; a human must open each task browser and select its website scope"
        );
    }
    if mount.desktop && settings.has_capability("computer-use") {
        eprintln!("(jeeves) desktop helper found; computer tools use the host injected per turn");
    }
    let exec_session_allow: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let exec_allow: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(settings.exec_allow.clone()));
    let write_approved_dirs: Arc<Mutex<Vec<PathBuf>>> =
        Arc::new(Mutex::new(settings.write_allow_dirs.clone()));
    if !search_enabled
        && !jeeves_tools::web::search_ready(settings.search_bing, settings.search_ddg)
    {
        eprintln!(
            "(jeeves) search not ready: no search key configured and the keyless backends are off (runtime.search_ddg=false, runtime.search_bing=false); search_web was not registered"
        );
    }
    let mut jobs_handle: Option<Arc<dyn jeeves_tools::jobs::JobRegistry>> = None;
    if settings.exec_enabled {
        let sandbox = if jeeves_tools::exec::sandbox_available() {
            "available"
        } else {
            "unavailable (commands will be refused)"
        };
        let allow = if settings.exec_allow.is_empty() {
            "empty (nothing is allowed)".to_string()
        } else {
            settings.exec_allow.join(", ")
        };
        let network = if settings.exec_network {
            "network allowed"
        } else {
            "network cut inside the sandbox (runtime.exec_network=1 enables it)"
        };
        let extra = if settings.exec_writable_roots.is_empty() {
            String::new()
        } else {
            format!(
                ", extra writable roots: {}",
                settings
                    .exec_writable_roots
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        let approval = if settings.approval == "on-request" {
            format!(
                ", asks you when nothing matches ({}s without an answer counts as a denial)",
                settings.approval_timeout_secs
            )
        } else {
            ", refuses outright when nothing matches (runtime.approval=on-request asks instead)"
                .to_string()
        };
        eprintln!(
            "(jeeves) exec tool enabled: sandbox {sandbox}, {network}, allow rules: {allow}{approval}{extra}"
        );
        let dropped =
            jeeves_tools::roots::resolve_roots(&[], &settings.exec_writable_roots, &settings.home)
                .dropped;
        if !dropped.is_empty() {
            eprintln!(
                "(jeeves) these extra writable roots were refused (they would hand over the control plane: home itself, an ancestor of home, or an entry in HOME_CONTROL): {}",
                dropped
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        let policy = exec_policy(settings, exec_allow.clone(), exec_session_allow.clone());
        tools.register_exclusive(jeeves_tools::exec::run_command(
            policy.clone(),
            settings.exec_foreground_timeout_secs,
        ));
        let ledger = jeeves_state::Jobs::new(pool.clone());
        let jobs_impl = jobs::Jobs::new(policy, settings.home.clone(), ledger)
            .with_foreground_timeout(settings.exec_foreground_timeout_secs)
            .with_notifier(notifier.clone())
            .with_execution_owner(execution_owner.map(|owner| owner as ExecutionOwner));
        jobs_impl.reconcile().await;
        let jobs: Arc<dyn jeeves_tools::jobs::JobRegistry> = Arc::new(jobs_impl);
        tools.register(jeeves_tools::jobs::job(Some(jobs.clone())));
        jobs_handle = Some(jobs);
        eprintln!(
            "(jeeves) background jobs available: run_command with background=true, plus the `job` tool (output / list / kill)"
        );
    }
    if settings.write_enabled {
        jeeves_runtime::tools::register_file_writes(
            &mut tools,
            settings,
            write_approved_dirs.clone(),
        );
        eprintln!(
            "(jeeves) file tools enabled: write_file / edit / apply_patch (isolated tasks write only their worktree; ordinary turns use their working directory, system temporary directories and configured extra roots; with no directory picked nothing can be written; on-request mode asks outside previously approved directories)"
        );
    }
    jeeves_tools::exec::prune_spill(&settings.home, 7);

    let mcp = if settings.permits_network() {
        jeeves_mcp::McpClient::connect_home(&settings.home).await
    } else {
        jeeves_mcp::McpClient::default()
    };
    for warning in mcp.warnings() {
        eprintln!("(jeeves) {warning}");
    }
    let servers = mcp.servers();
    let count = mcp.tools().len();
    if !servers.is_empty() {
        eprintln!(
            "(jeeves) MCP: connected {} servers ({count} tools): {}",
            servers.len(),
            servers.join(", ")
        );
    }
    BuiltinTools {
        browser,
        tools,
        jobs: jobs_handle,
        exec_allow,
        exec_session_allow,
        write_approved_dirs,
        mcp,
    }
}

#[cfg(test)]
#[path = "tool_composition_tests.rs"]
mod composition_tests;
