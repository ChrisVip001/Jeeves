//! Turn lifecycle facade; stages share the same fresh/recovered execution contracts.

pub(crate) mod driver {
    pub use jeeves_harness::turn_driver::{DriveTask, drive_task};
}

pub(crate) mod initial {
    pub use jeeves_harness::turn_initial::{InitialExecution, StartInput, restore};
}

pub use jeeves_harness::turn_entry::{ConversationTurn, Origin, execute_turn, run_turn};
pub(crate) use jeeves_harness::turn_finalize::finalize_turn;
pub(crate) use jeeves_harness::turn_lifecycle::{
    TurnGuard, checkpoint_outlet, drain_queue, fail_turn,
};
pub(crate) use jeeves_runtime::turn_chat_operations as operations;
pub(crate) use jeeves_runtime::turn_lifecycle::new_turn_id;
pub(crate) use jeeves_runtime::turn_state::FinishedTurn;

pub(crate) use context::TurnFrame;
#[cfg(test)]
pub(crate) use context::interruptible;
pub(crate) use context::resolve_turn_cwd;
pub(crate) use context::session_cwd;
pub(crate) use jeeves_harness::turn_execution::full_turn;
pub(crate) use jeeves_runtime::meter;
pub(crate) use jeeves_runtime::turn_context as context;
pub(crate) use jeeves_runtime::turn_prompt as prompt;

pub(crate) use prompt::PromptParts;

#[cfg(test)]
pub(crate) use history::fold_tool_activity;
#[cfg(test)]
pub(crate) use history::strip_echoed_footer;
#[cfg(test)]
pub(crate) use jeeves_runtime::turn_history as history;
#[cfg(test)]
pub(crate) use jeeves_runtime::turn_title as title;
pub(crate) use prompt::build_system;
pub(crate) use prompt::capability_note;
pub(crate) use prompt::load_soul;
pub(crate) use prompt::thin_soul_for;

#[cfg(test)]
#[path = "turn/plan_tests.rs"]
mod plan_tests;

#[cfg(test)]
pub(crate) use jeeves_runtime::turn_failure as failure;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod operations_tests;
