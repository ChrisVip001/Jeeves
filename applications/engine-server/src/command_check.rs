//! `Acceptance::CommandSucceeds` on the workbench host via the shared runtime command runner.

pub(crate) use jeeves_runtime::command_check::ExecRunner;
use std::path::PathBuf;

impl crate::Server {
    /// The runner for one verification. `None` policy when exec is off.
    pub(crate) fn check_runner(
        &self,
        ctx: jeeves_tools::ToolCtx,
        root: Option<&std::path::Path>,
        worktree: Option<PathBuf>,
    ) -> std::sync::Arc<ExecRunner> {
        let settings = self.settings();
        let policy = settings.exec_enabled.then(|| {
            let mut policy = crate::server::tools::exec_policy(
                &settings,
                self.host.exec_allow.clone(),
                self.host.exec_session_allow.clone(),
            );
            policy.worktree = worktree;
            policy
        });
        std::sync::Arc::new(ExecRunner {
            registry: self.host.tools.clone(),
            ctx,
            policy,
            log_dir: root.map(|r| r.join("checks")),
        })
    }
}
