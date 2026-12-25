#![cfg_attr(not(test), deny(unused_crate_dependencies))]
//! Shared execution, scheduling, delegation and storage. No product or vendor code.

mod authority;
mod execution;
mod goal;
pub mod scheduler;
pub mod storage;

pub use authority::{Delegation, Intent, Journal, Lease, Phase, Receipt, Scope};
pub use execution::{Outcome, run};
pub use goal::Goal;
pub use storage::Store;
