//! Deterministic runtime control: lifecycle, checkpoints, recovery, permissions, and metering.
pub mod agents_md;
pub mod approval;
pub mod checkpoint;
pub mod command_check;
pub mod context_budget;
pub mod contract;
pub mod events;
pub mod input;
mod job_delivery;
pub mod jobs;
#[cfg(test)]
mod jobs_tests;
pub mod ledger_writer;
pub mod lifecycle;
pub mod meter;
pub mod model;
pub mod permissions;
pub mod recovery;
pub mod restore;
pub mod resume_timing;
pub mod revisions;
pub mod runtime_engine;
pub mod settlement;
pub mod task_git;
pub mod task_worktree;
pub mod tools;
pub mod triggers;
pub mod turn_attachments;
pub mod turn_capability;
pub mod turn_context;
pub mod turn_history;
pub mod turn_prompt;
pub mod turn_title;
pub mod waits;

pub use jeeves_verification::verify::{CommandRunner, SourceCheckFn};
