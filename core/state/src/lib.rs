//! `jeeves-state` — everything Jeeves remembers lives in this one SQLite file.
//!
//! The app-server runtime owns database access; browser, gateway, and SDK clients use
//! JSON-RPC. Embedded runtimes can still be started in separate processes (CLI, scheduler,
//! or MCP), so SQLite WAL and connection-level busy timeouts remain necessary. Production execution startup takes the OS ownership lock in `lock` before recovery.
//! Memory-only state users still rely on SQLite transactions; this crate never acquires that lock itself.
//!
//! Layers:
//!   * `db`        open / migrate
//!   * `ledger`    the append-only record of every turn (the rebuild source)
//!   * `facts`     semantic memory (FTS5 retrieval)
//!   * `episodes`  episodic memory
//!   * `chat`      the conversation *view* + sessions (a session is just a tag on chat_log)
//!   * `fts`       turn human input into a safe FTS5 query string

/// Define a typed handle to a store in the shared SQLite pool.
macro_rules! sqlite_store {
    ($(#[$attr:meta])* $name:ident) => {
        $(#[$attr])*
        #[derive(Clone)]
        pub struct $name {
            pool: SqlitePool,
        }
        impl $name {
            pub fn new(pool: SqlitePool) -> Self {
                Self { pool }
            }
        }
    };
}

pub mod admission;
pub mod amendments;
pub mod approval_push;
pub mod approvals;
pub mod artifacts;
pub mod browser;
pub mod channel_inbox;
pub mod chat;
pub mod checkpoints;
pub mod completions;
pub mod conformance;
pub mod control_leases;
pub mod db;
pub mod deliveries;
pub mod desktop;
pub mod devices;
pub mod dispatch;
pub mod document_journal;
pub mod edit_checks;
pub mod engine_store;
pub mod episodes;
pub mod events;
pub mod executor;
pub mod external_actions;
pub mod external_waits;
pub mod facts;
pub mod fts;
pub mod git_checkpoints;
pub mod grants;
pub mod human_pauses;
pub mod interactions;
pub mod jobs;
pub mod ledger;
pub mod local_task;
pub mod lock;
pub mod model_calls;
pub mod notices;
pub mod operations;
pub mod plans;
pub mod queue;
pub mod receipts;
pub mod research;
pub mod responsibilities;
pub mod responsibility_clock;
pub mod responsibility_events;
pub mod responsibility_runs;
pub mod reviews;
pub mod runs;
pub mod schedule_completions;
pub mod schedule_jobs;
pub mod scheduler;
pub mod schedules;
pub mod session_permissions;
pub mod steps;
pub mod store;
pub mod task_evidence;
pub mod task_sources;
pub mod tasks;
pub mod triggers;
pub mod usage;
pub mod verification;
pub mod waits;
pub mod wake_inbox;
pub mod workbench;

pub use approvals::{ApprovalLogRow, Approvals};
pub use artifacts::{ArtifactRow, Artifacts};
pub use chat::{Chat, MessageRow, SessionRow};
pub use checkpoints::{CheckpointRow, Checkpoints};
pub use db::open;
pub use deliveries::{Deliveries, DeliveryRow, NewDelivery};
pub use edit_checks::EditChecks;
pub use episodes::{EpisodeRow, Episodes};
pub use events::{EventRow, Events};
pub use facts::{FactMeta, FactRow, Facts};
pub use grants::{Grant, GrantRequest, Grants, grant_covers};
pub use jobs::{JobRow, Jobs};
pub use ledger::{EntryRow, Ledger, NewEntry, TurnRow};
pub use plans::Plans;
pub use queue::{Queue, QueuedMessage};
pub use receipts::{ReceiptRow, Receipts};
pub use runs::{RunRow, RunStatus, Runs};
pub use schedule_jobs::{ScheduleJobRow, ScheduleJobs};
pub use schedules::{ScheduleRow, Schedules};
pub use steps::{NewStep, StepRow, Steps};
pub use store::{EpisodicStore, SemanticStore};
pub use tasks::{NewTask, TaskRow, TaskStatus, Tasks};
pub use usage::{Usage, UsageByModel, UsageSummary};
pub use wake_inbox::{WakeInbox, WakeOutcome, WakeRow};

#[cfg(test)]
#[path = "state_tests.rs"]
mod state_tests;

#[cfg(test)]
#[path = "conformance_tests.rs"]
mod conformance_tests;

#[cfg(test)]
mod dispatch_tests;

#[cfg(test)]
mod completion_tests;

#[cfg(test)]
mod schedule_completion_tests;

#[cfg(test)]
mod checkpoint_round_tests;

#[cfg(test)]
mod goal_draft_tests;

#[cfg(test)]
mod memory_edit_tests;

#[cfg(test)]
mod external_wait_tests;

#[cfg(test)]
mod human_pause_tests;

#[cfg(test)]
mod operation_tests;

#[cfg(test)]
mod verification_tests;

#[cfg(test)]
mod admission_tests;

#[cfg(test)]
mod lock_tests;
