use jeeves_config::Settings;
use jeeves_infra::tools::ToolCtx;
use jeeves_infra::tools::ToolRegistry;
pub(crate) use jeeves_runtime::tools::{
    Injections, enabled_tools, exec_policy, tool_ctx, tool_result_budget,
};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crate::{Server, jobs, lock};

impl Server {
    /// The environment handed to handlers when executing tools. **Constructed in exactly one place**
    /// (shared by turn and subagent) — adding a field can never miss a path.
    ///
    /// `approval` is this turn's approval channel: the subagent passes `None` (it must not block on a human).
    pub(crate) fn tool_ctx(
        &self,
        session_id: &str,
        cwd: Option<std::path::PathBuf>,
        approval: Option<Arc<dyn jeeves_infra::tools::approval::ApprovalBroker>>,
    ) -> ToolCtx {
        let settings = self.settings();
        tool_ctx(
            &self.facts,
            &self.episodes,
            &self.chat,
            &settings.home,
            Injections {
                session_id: session_id.to_string(),
                cwd,
                approval,
                jobs: self.jobs.clone(),
                computer_use: None,
            },
        )
    }

    /// Turn context with the desktop host injected. Only the two turn paths call this; a
    /// connector or a test that has no Arc<Server> uses `tool_ctx` and gets no desktop tools.
    pub(crate) fn turn_tool_ctx(
        &self,
        session_id: &str,
        cwd: Option<std::path::PathBuf>,
        approval: Option<Arc<dyn jeeves_infra::tools::approval::ApprovalBroker>>,
    ) -> ToolCtx {
        let mut ctx = self.tool_ctx(session_id, cwd, approval);
        if self.settings().desktop_helper.is_some() {
            let host: Arc<dyn jeeves_infra::tools::computer_use::ComputerUseHost> = Arc::new(
                crate::desktop::DesktopTools::new(self.pool.clone(), self.browser.clone()),
            );
            ctx.computer_use = Some(host);
        }
        ctx
    }
}

/// The built-in tool table, plus the two live cells the approval answer writes into.
///
/// Bundled instead of growing the return tuple: every new shared cell would otherwise add a
/// positional element at every call site, and a swapped pair of `Arc`s compiles happily.
pub(crate) struct BuiltinTools {
    pub(crate) browser: Arc<crate::browser::BrowserHost>,
    pub(crate) tools: ToolRegistry,
    pub(crate) jobs: Option<Arc<dyn jeeves_infra::tools::jobs::JobRegistry>>,
    /// See `Server::exec_allow` — same `Arc` the exec policy holds.
    pub(crate) exec_allow: Arc<Mutex<Vec<String>>>,
    /// See `Server::exec_session_allow` — same `Arc` the exec policy holds.
    pub(crate) exec_session_allow: Arc<Mutex<Vec<String>>>,
    /// See `Server::write_approved_dirs` — same `Arc` the write policy holds.
    pub(crate) write_approved_dirs: Arc<Mutex<Vec<PathBuf>>>,
    /// The connected MCP servers, kept so an orderly shutdown can end their sessions.
    pub(crate) mcp: jeeves_infra::mcp::McpClient,
}

/// Built-in tools, plus MCP tools configured in `<home>/mcp.json`.
///
/// An unreachable MCP server only leaves a warning on stderr and Jeeves starts as usual —
/// a misconfigured server must not keep the whole assistant from starting (the same rule as
/// "a tool execution failure must not crash a turn"). Managed search connects lazily on a web
/// call, independently of mcp.json. Built-in tool table + background job
/// table (the job table is built alongside `run_command`; both share one exec policy, same return place).
pub(crate) async fn builtin_tools(
    settings: &Settings,
    pool: sqlx::SqlitePool,
    notifier: Option<Arc<dyn jeeves_infra::tools::notify::Notifier>>,
    execution_owner: Option<Arc<lock::DaemonLock>>,
) -> BuiltinTools {
    let browser = crate::browser::BrowserHost::new(
        pool.clone(),
        settings.home.clone(),
        settings.browser.clone(),
    )
    .await;
    let primary = super::search_mcp::handler(&settings.home);
    let search_enabled = primary.is_some();
    let mut tools = jeeves_infra::tools::handlers::build_default_with_web(primary);
    if browser.available() {
        let host: Arc<dyn jeeves_infra::tools::browser::BrowserHost> = browser.clone();
        tools.register_exclusive(jeeves_infra::tools::browser::browser_observe(host.clone()));
        tools.register_exclusive(jeeves_infra::tools::browser::browser_act(host.clone()));
        tools.register_exclusive(jeeves_infra::tools::browser::browser_batch(host));
        if settings.browser_view_only {
            tools.set_browser_view_only();
            eprintln!("(jeeves) browser is view-only; write actions are refused before approval");
        }
        eprintln!(
            "(jeeves) browser components ready; a human must open each task browser and select its website scope"
        );
    }
    if settings
        .desktop_helper
        .as_deref()
        .is_some_and(|p| p.is_absolute() && p.is_file())
    {
        tools.register_exclusive(jeeves_infra::tools::computer_use::computer_observe());
        tools.register_exclusive(jeeves_infra::tools::computer_use::computer_act());
        eprintln!("(jeeves) desktop helper found; computer tools use the host injected per turn");
    }
    let exec_session_allow: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let exec_allow: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(settings.exec_allow.clone()));
    let write_approved_dirs: Arc<Mutex<Vec<PathBuf>>> =
        Arc::new(Mutex::new(settings.write_allow_dirs.clone()));
    if !search_enabled && !jeeves_infra::tools::web::search_ready() {
        eprintln!(
            "(jeeves) search not ready: no search key configured and the keyless backends are off (JEEVES_SEARCH_DDG=0, JEEVES_SEARCH_BING=0); search_web was not registered"
        );
    }
    let mut jobs_handle: Option<Arc<dyn jeeves_infra::tools::jobs::JobRegistry>> = None;
    if settings.exec_enabled {
        let sandbox = if jeeves_infra::tools::exec::sandbox_available() {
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
            "network cut inside the sandbox (JEEVES_EXEC_NETWORK=1 enables it)"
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
            ", refuses outright when nothing matches (JEEVES_APPROVAL=on-request asks instead)"
                .to_string()
        };
        eprintln!(
            "(jeeves) exec tool enabled: sandbox {sandbox}, {network}, allow rules: {allow}{approval}{extra}"
        );
        let dropped = jeeves_infra::tools::roots::resolve_roots(
            &[],
            &settings.exec_writable_roots,
            &settings.home,
        )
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
        tools.register_exclusive(jeeves_infra::tools::exec::run_command(policy.clone()));
        let ledger = jeeves_state::Jobs::new(pool.clone());
        let jobs_impl = jobs::Jobs::new(policy, settings.home.clone(), ledger)
            .with_notifier(notifier.clone())
            .with_execution_owner(execution_owner);
        jobs_impl.reconcile().await;
        let jobs: Arc<dyn jeeves_infra::tools::jobs::JobRegistry> = Arc::new(jobs_impl);
        tools.register(jeeves_infra::tools::jobs::job(Some(jobs.clone())));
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
            "(jeeves) file tools enabled: write_file / edit / apply_patch (coding tasks write only their worktree; ordinary turns use their working directory + extra roots; with no directory picked nothing can be written; on-request mode asks outside previously approved directories)"
        );
    }
    match jeeves_infra::connectors::config::load(&settings.home) {
        Ok(config) => {
            if let Some(calendar) = config.calendar.clone() {
                crate::connector_settings::register_native(
                    &mut tools,
                    "calendar",
                    jeeves_infra::connectors::calendar::calendar_list_tool(calendar),
                );
                eprintln!("(jeeves) connector calendar enabled: calendar_list — read-only");
            }
            if let Some(email) = config.email.clone() {
                crate::connector_settings::register_native(
                    &mut tools,
                    "email",
                    jeeves_infra::connectors::email::email_read_tool(email.clone()),
                );
                if email.allow_recipients.is_empty() {
                    eprintln!(
                        "(jeeves) connector email is configured but its allowlist is empty — email_read is enabled; email_send was not registered"
                    );
                } else {
                    crate::connector_settings::register_native(
                        &mut tools,
                        "email",
                        jeeves_infra::connectors::email::email_send_tool(email.clone()),
                    );
                    eprintln!(
                        "(jeeves) connector email enabled: email_read + email_send — {}",
                        if email.live {
                            "live (each recipient and content is approved separately)"
                        } else {
                            "draft mode (writes to outbox only, never sends)"
                        }
                    );
                }
            }
            if let Some(feishu) = config.feishu.clone() {
                if feishu.identity() == Ok("user") {
                    jeeves_infra::connectors::feishu_oauth::spawn_renewer(
                        feishu.clone(),
                        settings.home.clone(),
                    );
                    eprintln!(
                        "(jeeves) Feishu sends as the user: the user token renews itself in the background"
                    );
                }
                if feishu.allow_recipients.is_empty() {
                    eprintln!(
                        "(jeeves) connector feishu is configured but its allowlist is empty (nobody can receive) — feishu_send was not registered; fill in allow_recipients in {}",
                        settings.home.join("connectors.json").display()
                    );
                } else {
                    let mode = if feishu.live {
                        "live (every send asks a person first)"
                    } else {
                        "draft mode (writes to outbox only, never sends)"
                    };
                    crate::connector_settings::register_native(
                        &mut tools,
                        "feishu",
                        jeeves_infra::connectors::feishu_send_tool(feishu),
                    );
                    eprintln!("(jeeves) connector feishu enabled: feishu_send — {mode}");
                }
            }
        }
        Err(e) => eprintln!(
            "(jeeves) the connector configuration has a problem; no connectors registered: {e}"
        ),
    }
    jeeves_infra::tools::exec::prune_spill(&settings.home, 7);

    let mcp = jeeves_infra::mcp::McpClient::connect_home(&settings.home).await;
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
