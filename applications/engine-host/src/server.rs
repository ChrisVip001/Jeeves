//! Server responsibilities, one file each: the `impl Server` blocks split by what they do.
//!
//! They live in a directory because they are one type's implementation, not five modules:
//! reading `lib.rs` should show a server, not a list of its parts.

pub mod approvals;
pub mod context;
pub use context::{EngineHandles, HostConfig, SessionControls};

pub mod controls;
pub mod events;
pub mod mcp_live;
pub mod quota;
pub mod runtime;
mod search_mcp;
pub mod settings;
pub mod settings_store;
pub mod tools;
pub mod turns;
pub use runtime::open;
