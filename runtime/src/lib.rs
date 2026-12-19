#![cfg_attr(not(test), deny(unused_crate_dependencies))]
//! Shared execution, scheduling, delegation and recovery. No product or vendor code.

mod authority;
mod execution;
mod recovery;
pub mod scheduler;
mod storage;

pub use authority::{Intent, Journal, Lease, Phase, Receipt, Scope};
pub use execution::{Outcome, run};
pub use recovery::Recoverable;
pub use storage::Store;
