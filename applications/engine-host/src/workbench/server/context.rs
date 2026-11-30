//! The three state slices `Server` is made of: handles into the one store, the controls of the
//! live conversation, and the host's configuration and adapters. Only the composition root
//! holds all three; a module that needs one slice names it.
use crate::workbench::{
    ActiveTurn, approval, capability, hosts, lock, memory_worker, models, permissions, server,
};
use jeeves_config::Settings;
use jeeves_provider::Resolved;
use jeeves_state::{Chat, Episodes, Facts};
use jeeves_tools::ToolRegistry;
use sqlx::sqlite::SqlitePool;
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Mutex, RwLock},
};
use tokio::sync::Mutex as AsyncMutex;

#[derive(Clone)]
pub struct EngineHandles {
    /// Handles into the one store: the pool and every typed table handle.
    pub pool: SqlitePool,
    /// Long tasks (migration 0014, rebuilt in 0017): identity, status, acceptance, budget,
    /// spent. Human-only switches live in task.rs; the goal loop is the engine that drives rounds.
    pub tasks: jeeves_state::Tasks,
    /// One row per execution of a task (migration 0017): "executed N times", what each cost.
    pub runs: jeeves_state::Runs,
    /// One row per tool call (migration 0017) — where idempotency lives: a step left `running`
    /// is never replayed, it waits for a human.
    pub steps: jeeves_state::Steps,
    /// The task timeline: verification rounds, budget refusals, contradictions.
    pub events: jeeves_state::Events,
    /// The deliverable list: files that really exist after a round.
    pub artifacts: jeeves_state::Artifacts,
    /// Messages queued to run **after** the turn in flight (0.16 follow-up, migration 0019).
    pub queue: jeeves_state::Queue,
    pub completions: Arc<jeeves_state::completions::Completions>,
    pub completion_lock: Arc<AsyncMutex<()>>,
    /// Turn checkpoints (migration 0013): a running turn's working memory, durable at each
    /// tool-results boundary — the fresh process resumes instead of replaying finished tools.
    pub checkpoints: jeeves_state::Checkpoints,
    /// Usage ledger (migration 0010): bookkeeping only, never enforced.
    pub usage: jeeves_state::Usage,
    /// The append-only turn ledger (migration 0020): the record `chat_log` is a view of.
    /// Written at finalize time; read back by the memory worker and the memory center.
    pub ledger: jeeves_state::Ledger,
    pub facts: Facts,
    pub episodes: Episodes,
    pub chat: Chat,
    /// Action grants and durable pending approvals (migration 0003).
    pub grants: jeeves_state::Grants,
    /// Approval audit ledger (M3b): who asked, and how it turned out.
    pub approval_log: jeeves_state::Approvals,
}

#[derive(Clone)]
pub struct SessionControls {
    /// The live conversation: running turns, their locks, approvals and session-scoped memory.
    pub turns: Arc<Mutex<jeeves_engine::ExecutionSlots<ActiveTurn>>>,
    pub capacity_changed: tokio::sync::watch::Sender<()>,
    /// One **write-section lock** per session: the serialisation point for a turn's
    /// write sections (history append / consolidation / compaction). Model-call
    /// sections never hold it — that would stall the session and keep interrupt out.
    /// Lazily created and **never removed**: removal would race two concurrent turns
    /// into holding two different locks.
    pub session_locks: Arc<Mutex<HashMap<String, Arc<AsyncMutex<()>>>>>,
    /// Turns a human just asked to suspend (`task/suspend`): at finalize time the checkpoint is
    /// kept as `suspended` instead of `abandoned` — pausing is not stopping.
    pub suspending: Arc<Mutex<HashSet<String>>>,
    /// Approval requests waiting for a human: `approval/respond` finds one by turn_id + request_id
    /// and delivers the answer back. Same lifecycle discipline as `turns` (the whole bucket is dropped when a turn ends).
    pub approvals: approval::Pending,
    /// Approval push transport (`hosts::approval_push`): the approval bridge and the device RPCs
    /// share this handle instead of a clone of the whole server.
    pub push: Arc<hosts::approval_push::PushHost>,
    /// The last turn's context breakdown per session — the memory center's meter.
    ///
    /// Written at assembly time (that is the only moment every section is in hand), read by
    /// `context/usage`. Absent = no turn has run yet, which the meter shows as "not measured"
    /// rather than a fake zero.
    pub context_usage: Arc<Mutex<HashMap<String, jeeves_protocol::ContextUsage>>>,
    /// Deferred-tool activations, per session (`JEEVES_TOOL_POLICY=deferred`).
    ///
    /// A session-scoped cell, not a per-turn one: `find_tools` runs in one turn and its
    /// result is read in the next, so a fresh set every turn would make the model rediscover
    /// the same tool on every message. In memory on purpose — a restarted server asks the
    /// model to search again, which is honest and cheap; a stale table on disk is neither.
    pub activations: Arc<Mutex<HashMap<String, jeeves_tools::ActivationSet>>>,
    /// Questions that outlived a restart, waiting for a human answer (version already bumped).
    pub restored_approvals: Arc<Mutex<Vec<jeeves_state::grants::PendingRow>>>,
    /// One-time yeses answered to restored questions: `tool\0args`. The resumed turn's re-ask
    /// consumes one instead of asking again.
    pub resume_yes: Arc<Mutex<std::collections::HashSet<String>>>,
    pub drain_epoch: Arc<std::sync::atomic::AtomicI32>,
    pub draining: Arc<std::sync::atomic::AtomicBool>,
    /// Session -> todo list (see todo.rs in jeeves-tools). Injected into the system prompt every turn,
    /// so it does not depend on history and compaction cannot wash it away.
    pub todo: Arc<jeeves_tools::todo::TodoBoard>,
}

#[derive(Clone)]
pub struct HostConfig {
    /// What the host booted with and what it attached: settings, models, tools and executors.
    pub settings: Arc<RwLock<Settings>>,
    pub boot_settings: Arc<Settings>,
    pub capacity_changed: tokio::sync::watch::Sender<()>,
    pub resolved: Arc<RwLock<Option<Resolved>>>,
    /// Multiple model profiles (`<home>/models.json`) and the credentials backend (see models.rs).
    /// Switching models = edit here + re-resolve the provider, no restart.
    pub models: models::Models,
    pub secrets: models::Secrets,
    /// Models resolved per tier (route.rs): each profile is resolved once — the provider
    /// client holds the connection pool. When a profile is edited/deleted, `reapply` invalidates the whole table.
    pub route_cache: Arc<std::sync::Mutex<std::collections::HashMap<String, Resolved>>>,
    /// The merged model catalog (built-in table + `<home>/models-catalog.json`), loaded
    /// once at boot. `model/save` validates against it; `model/list` shows it.
    pub catalog: Arc<jeeves_provider::catalog::Catalog>,
    pub permissions: Arc<permissions::Policies>,
    /// The live allow table (`execAllow`): the cell the exec policy reads, replaced whole by
    /// `config/write`, so a revoked rule stops matching on the next call.
    pub exec_allow: Arc<Mutex<Vec<String>>>,
    /// Commands a human answered "always allow in this session" to, live for this process: the very same cell the
    /// exec tool reads (`ExecPolicy::session_allow`), so the next call sees the yes immediately —
    /// not after a restart. Never persisted (that is `settings.json`'s `execAllow`).
    pub exec_session_allow: Arc<Mutex<Vec<String>>>,
    /// Directories a write was approved for ("always allow in this session" / "remember this one"), same idea: the cell is
    /// shared with `WritePolicy::approved_dirs`, so the next write skips the question. The
    /// persisted half comes from `settings.json`'s `writeAllowDirs` at startup.
    pub write_approved_dirs: Arc<Mutex<Vec<PathBuf>>>,
    /// MCP connections; ended politely (HTTP `DELETE`) when the stdio loop finishes.
    pub mcp: Arc<server::mcp_live::McpLive>,
    pub tools: Arc<ToolRegistry>,
    /// Capability cards, cached in memory for 60 seconds each.
    pub capabilities: capability::Cards,
    /// Notifier (M3a): a side path; None when unconfigured.
    pub notifier: Option<Arc<dyn jeeves_tools::notify::Notifier>>,
    /// Background job table (switched on/off together with `JEEVES_EXEC`).
    pub jobs: Option<Arc<dyn jeeves_tools::jobs::JobRegistry>>,
    /// The background memory worker (`open()` attaches it; tests and embedders may not).
    /// Its absence is not a degradation: `finalize_turn` falls back to doing the same
    /// work inline, so a library user who never starts a runtime still gets memory.
    pub memory_worker: Option<Arc<memory_worker::MemoryWorker>>,
    /// Edge hosts (`hosts/`) supervise their own processes and hold their own state; the server
    /// keeps only these handles and never lends itself to them.
    pub browser: Arc<hosts::browser::BrowserHost>,
    pub _execution_owner: Option<Arc<lock::DaemonLock>>,
    pub extension: Arc<dyn crate::extension::AssistantExtension<crate::workbench::Server>>,
}

impl HostConfig {
    /// A snapshot of the current settings; concurrent writes only affect the next turn.
    pub fn settings(&self) -> Settings {
        self.settings
            .read()
            .expect("the settings lock should not be poisoned")
            .clone()
    }
}

impl SessionControls {
    /// One write-section lock per session: lazily created and never removed, because removal
    /// would race two turns into holding two different locks.
    pub fn session_write_lock(&self, session_id: &str) -> Arc<AsyncMutex<()>> {
        let mut locks = self
            .session_locks
            .lock()
            .expect("the session_locks should not be poisoned");
        locks
            .entry(session_id.to_string())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    }
}

impl HostConfig {
    pub fn set_resolved(&self, resolved: Option<Resolved>) {
        *self
            .resolved
            .write()
            .expect("the resolved lock should not be poisoned") = resolved;
    }

    pub fn set_settings_only(&self, settings: Settings) {
        *self
            .settings
            .write()
            .expect("the settings lock should not be poisoned") = settings;
    }

    pub fn notify_capacity(&self) {
        self.capacity_changed.send_replace(());
    }
}

/// A settings write is a host state change plus a capacity signal to the live sessions.
pub fn set_settings(host: &HostConfig, sessions: &SessionControls, settings: Settings) {
    *host
        .settings
        .write()
        .expect("the settings lock should not be poisoned") = settings;
    sessions.capacity_changed.send_replace(());
}
