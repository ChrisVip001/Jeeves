//! Turn lifecycle facade; stages share the same fresh/recovered execution contracts.

pub mod initial {
    pub use jeeves_exec_autonomous::turn_initial::StartInput;
    #[cfg(test)]
    pub use jeeves_exec_autonomous::turn_initial::restore;
}

pub use jeeves_exec_autonomous::turn_entry::{ConversationTurn, Origin, execute_turn, run_turn};
#[cfg(test)]
pub use jeeves_exec_autonomous::turn_lifecycle::fail_turn;
pub use jeeves_exec_autonomous::turn_lifecycle::{TurnGuard, drain_queue};
pub use jeeves_runtime::turn_chat_operations as operations;

#[cfg(test)]
pub use context::interruptible;
pub use context::resolve_turn_cwd;
pub use context::session_cwd;
pub use jeeves_exec_autonomous::turn_prompt as prompt;
pub use jeeves_provider::meter;
pub use jeeves_runtime::turn_context as context;

pub use prompt::PromptParts;

#[cfg(test)]
pub use history::fold_tool_activity;
#[cfg(test)]
pub use history::strip_echoed_footer;
#[cfg(test)]
pub use jeeves_runtime::turn_history as history;
#[cfg(test)]
pub use jeeves_runtime::turn_title as title;
pub use prompt::build_system;
pub use prompt::capability_note;
pub use prompt::load_soul;
pub use prompt::thin_soul_for;

#[cfg(test)]
#[path = "turn/plan_tests.rs"]
mod plan_tests;
#[cfg(test)]
#[path = "turn/tests.rs"]
mod tests;

#[cfg(test)]
pub use jeeves_runtime::turn_failure as failure;

#[cfg(test)]
mod operations_tests;
