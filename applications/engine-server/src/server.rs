//! Server responsibilities, one file each: the `impl Server` blocks split by what they do.
//!
//! They live in a directory because they are one type's implementation, not five modules:
//! reading `lib.rs` should show a server, not a list of its parts.

pub(crate) mod context;
pub(crate) use context::{EngineHandles, HostConfig, SessionControls};

pub(crate) mod controls;
pub(crate) mod events;
pub(crate) mod mcp_live;
pub(crate) mod runtime;
mod search_mcp;
pub(crate) mod settings;
pub(crate) mod tools;
pub use runtime::open;
