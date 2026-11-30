//! Generic headless engine host, workbench state, edge hosts and extension boundary.

pub mod admin;
pub mod connector_settings;
pub mod connector_wait;
pub mod control_lease;
pub mod error;
pub mod extension;
pub mod host;
pub mod hosts;
pub mod secrets;
pub mod task_binding;
pub mod task_dispatch;
pub mod task_waits;
pub mod workbench;

pub use extension::{AssistantExtension, NoopAssistant};
pub use host::AssistantHost;
pub use workbench::wake;
