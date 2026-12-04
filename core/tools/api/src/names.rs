//! Tool names and session prefixes the contract itself has to know.
//!
//! The registry special-cases a few built-ins (delegation never takes a mutation lease, the
//! merged `memory` tool reads for some actions), and hooks tell a subagent's session apart.
//! `jeeves-tools` defines those tools with these same constants.

/// The delegation tool.
pub const DELEGATE_TASK: &str = "delegate_task";
/// Session-id prefix of a delegated child; lifecycle hooks read it as the agent id.
pub const SUBAGENT_SESSION_PREFIX: &str = "subagent:";
/// Tool name of the merged memory tool.
pub const MEMORY: &str = "memory";

/// Actions of `memory` that only read.
pub fn is_memory_read_action(action: &str) -> bool {
    matches!(action, "search" | "list")
}
