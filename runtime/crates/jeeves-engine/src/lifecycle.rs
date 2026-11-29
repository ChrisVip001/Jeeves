//! Durable task and run states shared by execution and persistence.
/// The strategy that owns one task run, fixed at admission for its entire lifetime.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskExecutor {
    React,
    ReviewedDocument,
    Workflow,
    Hybrid,
}

impl TaskExecutor {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::React => "react",
            Self::ReviewedDocument => "reviewed_document",
            Self::Workflow => "workflow",
            Self::Hybrid => "hybrid",
        }
    }
}

impl TryFrom<String> for TaskExecutor {
    type Error = String;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        match value.as_str() {
            "react" => Ok(Self::React),
            "reviewed_document" => Ok(Self::ReviewedDocument),
            "workflow" => Ok(Self::Workflow),
            "hybrid" => Ok(Self::Hybrid),
            _ => Err(format!("Unknown task executor: {value}")),
        }
    }
}

/// The lifecycle of a task. Terminal states close the row; `needs_attention` does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStatus {
    /// Created, no run started yet.
    Pending,
    /// A run is carrying it right now.
    Running,
    /// A human pressed pause (or the process restarted mid-run).
    Suspended,
    /// Something a machine cannot settle: verification failed, budget spent, side effect unlanded.
    NeedsAttention,
    /// Acceptance conditions all passed (and the judge, if any, agreed).
    Done,
    /// The loop's own verdict: not achievable / round cap / the turn itself failed.
    Failed,
    /// A human stopped it. Never resumes on its own.
    Cancelled,
}

impl TaskStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Suspended => "suspended",
            Self::NeedsAttention => "needs_attention",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    /// Parse a stored value. `needsAttention` is accepted too: clients speak camelCase.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "pending" => Some(Self::Pending),
            "running" => Some(Self::Running),
            "suspended" => Some(Self::Suspended),
            "needs_attention" | "needsAttention" => Some(Self::NeedsAttention),
            "done" => Some(Self::Done),
            "failed" => Some(Self::Failed),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }

    /// Still alive: a human or a turn can push it forward. `needs_attention` is open on
    /// purpose — that is exactly the state where a person is expected to look.
    pub fn is_open(self) -> bool {
        matches!(
            self,
            Self::Pending | Self::Running | Self::Suspended | Self::NeedsAttention
        )
    }

    pub fn is_terminal(self) -> bool {
        !self.is_open()
    }
}

impl std::fmt::Display for TaskStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl TryFrom<String> for TaskStatus {
    type Error = String;
    fn try_from(raw: String) -> Result<Self, Self::Error> {
        Self::parse(&raw).ok_or_else(|| format!("unknown task status: {raw}"))
    }
}

impl TaskStatus {
    pub fn terminal_run(self) -> Option<RunStatus> {
        match self {
            Self::Done => Some(RunStatus::Completed),
            Self::Failed => Some(RunStatus::Failed),
            Self::Cancelled => Some(RunStatus::Cancelled),
            _ => None,
        }
    }
}
/// The lifecycle of one run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunStatus {
    Running,
    /// Stopped at a boundary a machine cannot settle: side effect unlanded, human needed.
    Waiting,
    Suspended,
    Completed,
    Failed,
    Cancelled,
}

impl RunStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Waiting => "waiting",
            Self::Suspended => "suspended",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

impl std::fmt::Display for RunStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}
