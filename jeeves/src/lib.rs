#![cfg_attr(not(test), deny(unused_crate_dependencies))]
//! One Jeeves product: identity, tasks, memory, commitments, workbench, handoff
//! and host assembly over the shared engine and environments.
pub mod codec;
pub mod commitments;
pub mod feishu;
mod followups;
mod handoff;
mod host;
pub mod identity;
pub mod memory;
pub mod service;
pub mod task;
pub mod workbench;

pub use host::home;
pub use identity::{LOCAL_OWNER, Principal};
pub use task::{Goal, Task};
pub use workbench::shell_environment;
pub use workbench::{
    CompactionConfig, ExecutionEvidence, GatewayConfig, GeneralConfig, GeneralEvent, GeneralHost,
    GeneralSessionView, GeneralTurn, McpServer, ProviderKind, SessionMeta, ShellMode,
    TranscriptEntry, apply_gateway_route, custom_key_env, service_login_spec,
};
