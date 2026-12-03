//! Lifecycle hooks: the owner's own commands and HTTP endpoints on engine events.
//!
//! `<home>/hooks.json` is owner-only control plane (`jeeves_tools::roots::HOME_CONTROL`): the model, the
//! file tools and the exec sandbox cannot write it, and there are no project-level hooks, so
//! opening a repository never runs its commands. Handlers run as the Runtime user outside the
//! exec sandbox, like the MCP servers `mcp.json` launches.
//!
//! The rules:
//!
//! 1. **Hooks only tighten.** A hook can block, rewrite a tool's input (which then passes the
//!    schema, the session policy and the approval card like any other input) and add context.
//!    It can never approve: `permissionDecision: "allow"` is reported and ignored.
//! 2. **Exit 2 is the only block by exit code.** Any other failure (spawn error, other exit
//!    code, timeout, non-2xx HTTP) lets the action proceed with a stderr line, unless the
//!    handler says `"onFailure": "block"` (gate events only).
//! 3. **The file is re-read when it changes.** A valid change applies to the next event; an
//!    invalid change keeps the last valid set; a removed file turns hooks off. Each says so.
//!
//! The crate also owns the wiring: `ToolHooks` for the registry's tool events (`registry`) and
//! the harness's turn events (`turn`). Engine crates call into it and keep no hook logic.
//!
//! The JSON contract (stdin payload, stdout decision) follows Claude Code's hooks, so a script
//! written for one works for the other on the shared events.

mod config;
mod events;
mod outcome;
mod registry;
mod run;
mod turn;

pub use config::{CONTEXT_CAP, Config, Event, FILE, parse};
pub use events::Scope;
pub use outcome::Outcome;
pub use registry::scope_of;
pub use run::Hooks;
pub use turn::{
    PromptVerdict, StopHook, StopHookFuture, installed, stop_hook, subagent_start,
    user_prompt_submit, with_context,
};

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "registry_tests.rs"]
mod registry_tests;
