//! `jeeves-tools` — the built-in tools: files, search, exec, web, memory, schedules, todo,
//! subagents, notifications and the browser/desktop schemas.
//!
//! The contract they are written against (`Tool`, `ToolCtx`, `ToolRegistry` and the host
//! seams) lives in `jeeves-tool-api` and is re-exported here at its old paths, so
//! `jeeves_tools::ToolRegistry` and `jeeves_tools::approval::…` keep working. Crates that only
//! need the contract (MCP, connectors, device hosts, hooks, packs) depend on `jeeves-tool-api`
//! directly and stay independent of the built-ins.
//!
//! **On failure, return the error as text to the model instead of crashing the loop.**

pub use jeeves_tool_api::*;
pub use jeeves_tool_api::{
    approval, edit_checks, evidence, file_seen, hooks, permissions, resources,
};

pub mod browser;
mod code_map;
pub mod computer_use;
pub mod edit_match;
pub mod exec;
pub mod fs;
pub mod fs_write;
pub mod handlers;
pub mod jobs;
pub mod memory_admin;
pub mod memory_tool;
pub mod messages;
pub mod notify;
mod notify_queue;
pub mod patch;
pub mod report;
pub mod roots;
pub mod schedules;
pub mod search;
pub mod snapshot;
pub mod source_scope;
pub mod subagent;
pub mod todo;
pub mod web;
mod write_target;

#[cfg(test)]
#[path = "tools_tests.rs"]
mod tools_tests;

#[cfg(test)]
#[path = "exec_tests.rs"]
mod exec_tests;

#[cfg(test)]
#[path = "roots_tests.rs"]
mod roots_tests;

#[cfg(test)]
#[path = "subagent_tests.rs"]
mod subagent_tests;

#[cfg(test)]
#[path = "approval_tests.rs"]
mod approval_tests;

#[cfg(test)]
#[path = "report_tests.rs"]
mod report_tests;

#[cfg(test)]
#[path = "notify_tests.rs"]
mod notify_tests;

#[cfg(test)]
#[path = "todo_tests.rs"]
mod todo_tests;

#[cfg(test)]
#[path = "fs_tests.rs"]
mod fs_tests;

#[cfg(test)]
#[path = "fs_write_tests.rs"]
mod fs_write_tests;

#[cfg(test)]
#[path = "edit_match_tests.rs"]
mod edit_match_tests;

#[cfg(test)]
#[path = "patch_tests.rs"]
mod patch_tests;

#[cfg(test)]
#[path = "web_tests.rs"]
mod web_tests;

#[cfg(test)]
#[path = "search_tests.rs"]
mod search_tests;
