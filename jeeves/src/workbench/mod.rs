//! The Jeeves workbench host on the shared kernel. Sessions keep the kernel's
//! persisted `AgentState` plus a compact display transcript and lightweight
//! workspace snapshots; the model adapter and shell environment are bound only here.
mod catalog;
mod config;
mod connections;
mod context;
mod contract;
mod decision;
mod delivery;
mod desktop;
mod env;
mod evidence;
mod guard;
mod hooks;
mod images;
mod instructions;
mod jobs;
mod mcp;
mod plan;
mod presets;
mod public_read;
mod recovery;
mod rewind;
mod session;
mod session_meta;
pub(crate) mod shell;
mod snapshot;
pub(crate) mod state;
mod suggestions;
mod turn;
mod usage;
mod workspace;

pub use jobs::cli as job_cli;
pub use mcp::cli as mcp_cli;
pub use mcp::daemon as mcp_daemon;
pub(crate) use presets::local_service_base;
pub use presets::service_login_spec;
pub use public_read::read_public;

pub use catalog::{CatalogModel, ModelCatalog};
use catalog::{default_effort, model_pricing};
pub(crate) use config::build_general_client;
pub use config::{
    CompactionConfig, GatewayConfig, GeneralConfig, ProviderKind, apply_gateway_route,
    custom_key_env,
};
use config::{context_window_for, key_env, model_error_text};
use context::COMPACT_PREFIX;
pub use decision::{Action as DecisionAction, Decision, DecisionReply, Kind as DecisionKind};
pub use delivery::{CommandOutcome, ExecutionEvidence, Verification};
use env::{EventSink, GeneralEnv};
use images::normalize_images;
use jeeves_kernel::{Agent, AgentState, Model, Reply, Request};
use jeeves_models::{Client, Delta, Error as ModelError, Provider, Reasoning};
pub use mcp::McpServer;
pub(crate) use recovery::Journal;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use session::SessionSlot;
pub use session_meta::{SessionMeta, SessionStore, ShellMode, WorktreeMeta};
pub use shell::shell_environment;
use snapshot::{Snapshots, Writer};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex, RwLock,
    atomic::{AtomicU64, Ordering},
};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::Mutex as AsyncMutex;
use usage::{Meter, Purpose};

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum GeneralEvent {
    User {
        text: String,
    },
    /// Discard only the provisional deltas of the current provider attempt.
    StreamReset,
    TextDelta {
        delta: String,
    },
    ReasoningDelta {
        delta: String,
    },
    ToolStart {
        id: String,
        command: String,
    },
    ToolOutput {
        id: String,
        stream: String,
        delta: String,
    },
    ToolEnd {
        id: String,
        ok: bool,
        status: String,
        output: String,
    },
    TurnDone {
        #[serde(default)]
        evidence: Box<ExecutionEvidence>,
        status: String,
        answer: Option<String>,
        model_calls: u64,
        input_tokens: u64,
        output_tokens: u64,
    },
    Error {
        message: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TranscriptEntry {
    Decision {
        request_id: String,
        action: DecisionAction,
        subject: String,
        text: String,
    },
    User {
        text: String,
    },
    Assistant {
        text: String,
    },
    Tool {
        id: String,
        command: String,
        status: String,
        output: String,
    },
    Error {
        message: String,
    },
    Compaction {
        note: String,
    },
    Shell {
        command: String,
        output: String,
        rc: Option<i64>,
        shared: bool,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GeneralSessionView {
    pub meta: SessionMeta,
    pub transcript: Vec<TranscriptEntry>,
}

#[derive(Clone, Debug, Serialize)]
pub struct GeneralTurn {
    pub evidence: ExecutionEvidence,
    pub session: GeneralSessionView,
    pub status: String,
    pub answer: Option<String>,
    pub model_calls: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

#[derive(Clone, Serialize, Deserialize, Default)]
struct TurnCheckpoint {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    evidence: Option<ExecutionEvidence>,
    /// Prefix of the next full checkpoint (or live history). Older files
    /// contain full states and need no migration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    history_prefix: Option<usize>,
    prompt: String,
    #[serde(default, deserialize_with = "session::checkpoint_state")]
    state: Option<AgentState<Value>>,
    transcript_len: usize,
    snapshot: Option<String>,
    #[serde(default)]
    prompt_images: Vec<String>,
    #[serde(default)]
    n: u64,
    #[serde(default)]
    after: Option<String>,
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    #[serde(default)]
    user_text: String,
}

#[derive(Clone, Serialize, Deserialize, Default)]
struct StoredSession {
    meta: SessionMeta,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    decision: Option<Decision>,
    #[serde(default)]
    confirm_all: bool,
    #[serde(default)]
    unattended: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    max_cost_usd: Option<f64>,
    #[serde(default)]
    usage_details: usage::Breakdown,
    // Legacy conversations already used the progress instruction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    progress_updates: Option<bool>,
    #[serde(default)]
    next_question: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    suggestion: Option<suggestions::Suggestion>,
    #[serde(default)]
    prompt: String,
    /// The first user request, kept verbatim across repeated compactions.
    #[serde(default)]
    original_prompt: String,
    #[serde(default)]
    state: Option<AgentState<Value>>,
    #[serde(default)]
    transcript: Vec<TranscriptEntry>,
    #[serde(default)]
    last_before: Option<String>,
    #[serde(default)]
    last_after: Option<String>,
    #[serde(default)]
    checkpoints: Vec<TurnCheckpoint>,
    #[serde(default)]
    config: Option<GeneralConfig>,
    #[serde(default)]
    prompt_images: Vec<String>,
    #[serde(default)]
    next_turn: u64,
    #[serde(default)]
    undo_after: Option<String>,
    #[serde(default)]
    undo_paths: Vec<String>,
    #[serde(default)]
    undo_expected: Option<String>,
    #[serde(default)]
    last_input: u64,
    #[serde(default)]
    last_cached: u64,
}

impl StoredSession {
    fn progress_updates(&self) -> bool {
        self.progress_updates.unwrap_or(true)
    }

    fn view(&self) -> GeneralSessionView {
        GeneralSessionView {
            meta: self.meta.clone(),
            transcript: self.transcript.clone(),
        }
    }
}

#[derive(Default)]
pub(crate) struct Interrupt {
    flag: std::sync::atomic::AtomicBool,
    notify: tokio::sync::Notify,
}

impl Interrupt {
    pub(crate) fn fired(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }
    fn fire(&self) {
        self.flag.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
        self.notify.notify_one();
    }
    async fn wait(&self) {
        loop {
            let notified = self.notify.notified();
            if self.flag.load(Ordering::SeqCst) {
                return;
            }
            notified.await;
        }
    }
}

pub(crate) struct BusyGuard {
    host: GeneralHost,
    id: String,
    turn_id: String,
    interrupt: Arc<Interrupt>,
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        if let Ok(mut busy) = self.host.inner.busy.lock() {
            busy.remove(&self.id);
        }
        if let Ok(mut active) = self.host.inner.active_turns.lock()
            && active.get(&self.id) == Some(&self.turn_id)
        {
            active.remove(&self.id);
        }
    }
}

struct HostInner {
    home: PathBuf,
    general_dir: PathBuf,
    store: SessionStore,
    config: RwLock<GeneralConfig>,
    chatgpt_refresh: AsyncMutex<()>,
    plan_sync: AsyncMutex<Option<(String, u64, String)>>,
    desktop: AsyncMutex<Option<desktop::OpenPanel>>,
    sessions: AsyncMutex<HashMap<String, Arc<AsyncMutex<SessionSlot>>>>,
    busy: Mutex<HashMap<String, Arc<Interrupt>>>,
    active_turns: Mutex<HashMap<String, String>>,
    approvals: Mutex<HashMap<String, SessionApprovals>>,
}

/// In-memory, session-scoped allowance for repeated critical actions of the
/// same category. Keyed to a stable scope so config, hooks, cwd, shell or
/// restart changes forget it; forks get a new session id and never inherit it.
#[derive(Clone, Default)]
pub(super) struct SessionApprovals {
    scope: String,
    keys: BTreeSet<String>,
}

#[derive(Clone)]
pub struct GeneralHost {
    inner: Arc<HostInner>,
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as u64)
}

pub(crate) fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

impl GeneralHost {
    pub fn open(home: impl AsRef<Path>) -> io::Result<Self> {
        let home = std::path::absolute(home.as_ref())?;
        let general_dir = home.join("general");
        std::fs::create_dir_all(&general_dir)?;
        let store = SessionStore::open(&general_dir)?;
        let config_path = general_dir.join("config.json");
        // Keep the repair UI available. A damaged config cannot authorize
        // inference with a fallback provider (see resolve_credentials).
        let config: GeneralConfig = jeeves_runtime::Store::load(config_path).unwrap_or_default();
        Ok(Self {
            inner: Arc::new(HostInner {
                home,
                general_dir,
                store,
                config: RwLock::new(config),
                chatgpt_refresh: AsyncMutex::new(()),
                plan_sync: AsyncMutex::new(None),
                desktop: AsyncMutex::new(None),
                sessions: AsyncMutex::new(HashMap::new()),
                busy: Mutex::new(HashMap::new()),
                active_turns: Mutex::new(HashMap::new()),
                approvals: Mutex::new(HashMap::new()),
            }),
        })
    }

    pub fn home(&self) -> &Path {
        &self.inner.home
    }

    pub(crate) fn session_meta(&self, id: &str) -> io::Result<Option<SessionMeta>> {
        self.inner.store.get(id)
    }

    pub(crate) fn session_index(&self) -> io::Result<Vec<SessionMeta>> {
        self.inner.store.list()
    }

    pub fn general_dir(&self) -> &Path {
        &self.inner.general_dir
    }

    pub fn mcp_list(&self) -> Result<Vec<(String, McpServer)>, String> {
        crate::workbench::mcp::list_servers(&self.inner.general_dir)
            .map_err(|error| error.to_string())
    }

    pub fn mcp_add(&self, name: &str, server: McpServer) -> Result<(), String> {
        crate::workbench::mcp::add_server(&self.inner.general_dir, name, server)
            .map_err(|error| error.to_string())
    }

    pub fn mcp_remove(&self, name: &str) -> Result<bool, String> {
        crate::workbench::mcp::remove_server(&self.inner.general_dir, name)
            .map_err(|error| error.to_string())
    }

    pub async fn mcp_tools(&self, name: &str, tool: Option<&str>) -> Result<Value, String> {
        crate::workbench::mcp::tools(&self.inner.general_dir, name, tool).await
    }

    pub async fn mcp_call(
        &self,
        name: &str,
        tool: &str,
        arguments: Value,
    ) -> Result<Value, String> {
        crate::workbench::mcp::call(&self.inner.general_dir, name, tool, arguments).await
    }
}

/// Send a session event to a bounded stream without dropping control events.
pub fn forward_event(tx: &tokio::sync::mpsc::Sender<GeneralEvent>, event: GeneralEvent) {
    if let Err(tokio::sync::mpsc::error::TrySendError::Full(event)) = tx.try_send(event)
        && !matches!(event, GeneralEvent::ToolOutput { .. })
    {
        let _ = tokio::task::block_in_place(|| tx.blocking_send(event));
    }
}
