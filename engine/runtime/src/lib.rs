//! Deterministic runtime control: lifecycle, checkpoints, recovery, permissions, and metering.
pub mod checkpoint;
pub mod command_check;
pub mod contract;
pub mod input;
pub mod lifecycle;
pub mod meter;
pub mod model;
pub mod permissions;
pub mod recovery;
pub mod restore;
pub mod revisions;
pub mod runtime_engine;
pub mod settlement;
pub mod tools;
pub mod triggers;
pub mod waits;

pub use jeeves_verification::verify::{CommandRunner, SourceCheckFn};
