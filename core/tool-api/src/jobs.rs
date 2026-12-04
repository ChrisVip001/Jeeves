//! The background-job seam. The tool layer knows only [`JobRegistry`]; the host owns the
//! processes, the output ring and the spill files.

/// A job's id (a restart-safe random string; see module docs).
pub type JobId = String;

/// A read of output.
#[derive(Debug, Clone)]
pub struct JobRead {
    /// New output starting from `cursor`.
    pub text: String,
    /// Where to resume next time.
    pub cursor: u64,
    pub running: bool,
    /// The ring overflowed: the bytes `dropped` mentions are gone.
    pub lossy: bool,
    pub dropped: u64,
    pub exit_code: Option<i32>,
}

#[derive(Debug, Clone)]
pub struct JobSummary {
    pub id: JobId,
    pub command: String,
    pub running: bool,
    pub exit_code: Option<i32>,
    pub bytes: u64,
}

/// The host capability for background jobs. The tool layer knows only this trait; the
/// implementation (process + ring + spill) lives in app-server — same discipline as `SubagentRunner`.
pub type JobFut<T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send>>;

pub trait JobRegistry: Send + Sync {
    /// Spawn a job. `owner` is the session name (the authorization fence); `cwd` means the
    /// same as foreground `run_command`'s `cwd` (writable roots are computed from it).
    fn spawn(
        &self,
        owner: &str,
        command: &str,
        cwd: Option<String>,
    ) -> JobFut<Result<JobId, String>>;
    /// Host-assigned task execution identity. Custom hosts may override this to persist it.
    fn spawn_for_run(
        &self,
        owner: &str,
        command: &str,
        cwd: Option<String>,
        _run_id: Option<String>,
    ) -> JobFut<Result<JobId, String>> {
        self.spawn(owner, command, cwd)
    }
    /// A checked host retains the permit beyond spawn, through process settlement.
    fn spawn_guarded(
        &self,
        owner: &str,
        command: &str,
        cwd: Option<String>,
        run_id: Option<String>,
        lease: Option<crate::resources::Lease>,
        worktree: Option<std::path::PathBuf>,
    ) -> JobFut<Result<JobId, String>> {
        if lease.is_some() || worktree.is_some() {
            return Box::pin(async {
                Err("This job host cannot retain mutation ownership".into())
            });
        }
        self.spawn_for_run(owner, command, cwd, run_id)
    }

    /// Read a slice. With `wait` true, wait a bounded while (until a result or the cap).
    fn output(
        &self,
        owner: &str,
        id: &JobId,
        cursor: u64,
        wait: bool,
    ) -> JobFut<Result<JobRead, String>>;
    /// Stop it. Returns "was it still running".
    fn kill(&self, owner: &str, id: &JobId) -> JobFut<Result<bool, String>>;
    /// This session's own jobs (nobody else's).
    fn list(&self, owner: &str) -> Vec<JobSummary>;
}
