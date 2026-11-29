use jeeves_config::Settings;
use jeeves_infra::tools::{ToolCtx, ToolRegistry};
use jeeves_state::{Chat, Episodes, Facts};
use std::sync::Arc;
/// The tool names each capability switch controls. `job` goes with `run_command`.
const EXEC_TOOLS: [&str; 2] = ["run_command", "job"];
const WRITE_TOOLS: [&str; 3] = ["write_file", "edit", "apply_patch"];

/// The table with every capability the settings leave off taken away. Cheap (tools are `Arc`s),
/// so a turn takes it fresh: the switches are read at turn start, never at boot.
pub fn enabled_tools(all: &ToolRegistry, settings: &Settings) -> ToolRegistry {
    let mut tools = all.clone();
    let off = [
        (settings.exec_enabled, &EXEC_TOOLS[..]),
        (settings.write_enabled, &WRITE_TOOLS[..]),
        (
            settings.delegate_enabled,
            &[jeeves_infra::tools::subagent::NAME][..],
        ),
    ];
    for (enabled, names) in off {
        if !enabled {
            for name in names {
                tools = tools.without(name);
            }
        }
    }
    tools
}

/// The in-turn tool-result budget (`JEEVES_TOOL_RESULT_*`). Turn and subagent share one policy — the subagent inherits the parent's discipline.
pub fn tool_result_budget(settings: &Settings) -> crate::agent_loop::budget::ToolResultBudget {
    crate::agent_loop::budget::ToolResultBudget {
        total_chars: settings.tool_result_total_chars.max(0) as usize,
        per_result_chars: settings.tool_result_max_chars.max(0) as usize,
        keep_recent: settings.tool_result_keep_recent.max(0) as usize,
    }
}

/// What gets injected into the handler for this turn: session name, approval channel.
///
/// Bundled into a struct instead of adding more parameters: they **always change together** (each new
/// injected handle would add a line at four call sites), and clippy stops at the 8th parameter anyway.
#[derive(Clone, Default)]
pub struct Injections {
    pub session_id: String,
    /// This turn's working directory; None = the process cwd.
    pub cwd: Option<std::path::PathBuf>,
    pub approval: Option<Arc<dyn jeeves_infra::tools::approval::ApprovalBroker>>,
    pub jobs: Option<Arc<dyn jeeves_infra::tools::jobs::JobRegistry>>,
    pub computer_use: Option<Arc<dyn jeeves_infra::tools::computer_use::ComputerUseHost>>,
}

pub fn tool_ctx(
    facts: &Facts,
    episodes: &Episodes,
    chat: &Chat,
    home: &std::path::Path,
    injected: Injections,
) -> ToolCtx {
    ToolCtx {
        on_uncertain: None,
        resource_lease: None,
        worktree: None,
        task_run_id: None,
        invocation_id: None,
        edit_checks: None,
        activate: None,
        facts: facts.clone(),
        episodes: episodes.clone(),
        chat: chat.clone(),
        home: home.to_path_buf(),
        session_id: injected.session_id,
        cwd: injected.cwd,
        approval: injected.approval,
        turn_limits: std::sync::Arc::new(jeeves_infra::tools::web::TurnLimits::from_env()),
        jobs: injected.jobs,
        computer_use: injected.computer_use,
        on_delta: None,
        web_receipt: None,
    }
}

pub fn register_file_writes(
    tools: &mut ToolRegistry,
    settings: &Settings,
    write_approved_dirs: Arc<std::sync::Mutex<Vec<std::path::PathBuf>>>,
) {
    let policy = jeeves_infra::tools::fs_write::WritePolicy {
        approval: settings.approval == "on-request",
        approval_timeout_secs: settings.approval_timeout_secs,
        extra_roots: settings.exec_writable_roots.clone(),
        approved_dirs: write_approved_dirs,
    };
    tools.register_exclusive(jeeves_infra::tools::fs_write::write_file(policy.clone()));
    tools.register_exclusive(jeeves_infra::tools::fs_write::edit(policy.clone()));
    tools.register_exclusive(jeeves_infra::tools::patch::apply_patch(policy));
}

/// Vault `(NAME, value)` pairs read when a command starts or its output is scrubbed.
pub fn vault_values(home: std::path::PathBuf) -> jeeves_infra::tools::exec::SecretsFn {
    jeeves_infra::tools::exec::SecretsFn(Arc::new(move || {
        let names = jeeves_config::vault::names(&home);
        if names.is_empty() {
            return Vec::new();
        }
        let mut store = jeeves_config::models::SecretStore::auto();
        names
            .into_iter()
            .filter_map(|name| {
                let value = jeeves_config::vault::get(&mut store, &home, &name)?;
                Some((name, value))
            })
            .collect()
    }))
}

/// Build the command execution policy from runtime settings and shared allow cells.
pub fn exec_policy(
    settings: &Settings,
    allow: Arc<std::sync::Mutex<Vec<String>>>,
    session_allow: Arc<std::sync::Mutex<Vec<String>>>,
) -> jeeves_infra::tools::exec::ExecPolicy {
    jeeves_infra::tools::exec::ExecPolicy {
        allow,
        timeout_secs: settings.exec_timeout_secs,
        network: settings.exec_network,
        approval: settings.approval == "on-request",
        approval_timeout_secs: settings.approval_timeout_secs,
        worktree: None,
        spill_dir: Some(settings.home.join("spill")),
        extra_roots: settings.exec_writable_roots.clone(),
        home: settings.home.clone(),
        session_allow,
        secrets: Some(vault_values(settings.home.clone())),
    }
}
