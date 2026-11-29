//! Turn lifecycle facade; stages share the same fresh/recovered execution contracts.

pub(crate) mod driver;

mod entry;
pub(crate) mod initial;
pub use entry::run_turn;
pub(crate) use entry::{ConversationTurn, Origin, TurnOutcome, execute_turn};
mod finalize;
pub(crate) use finalize::finalize_turn;
pub(crate) use jeeves_runtime::turn_settlement as settlement;
pub(crate) use jeeves_runtime::turn_state::FinishedTurn;
use settlement::{Settlement, settle_task};
mod lifecycle;
pub(crate) use jeeves_runtime::turn_accounting as accounting;
pub(crate) use jeeves_runtime::turn_chat_operations as operations;
pub(crate) use lifecycle::TurnGuard;
pub(crate) use lifecycle::checkpoint_outlet;
pub(crate) use lifecycle::drain_queue;
pub(crate) use lifecycle::fail_turn;
pub(crate) use lifecycle::new_turn_id;
use lifecycle::retry_outlet;

use context::PRELOOP_TIMEOUT;
pub(crate) use context::TurnFrame;
pub(crate) use context::interruptible;
pub(crate) use context::resolve_turn_cwd;
use context::retrieve_memory;
pub(crate) use context::session_cwd;
pub(crate) use jeeves_runtime::meter;
pub(crate) use jeeves_runtime::turn_context as context;
mod execution;
pub(crate) use execution::FullTurn;
pub(crate) use execution::full_turn;
pub(crate) use jeeves_runtime::turn_prompt as prompt;

pub(crate) use prompt::PromptParts;

use attachments::resolve_attachments;
use history::FORCED_RETRY_TURNS;
pub(crate) use history::HistoryStats;
pub(crate) use history::Loaded;
use history::SUMMARY_RESERVE_TOKENS;
pub(crate) use history::fold_tool_activity;
use history::is_context_overflow;
use history::load_history;
pub(crate) use history::strip_echoed_footer;
use jeeves_runtime::context_budget::budget_tokens;
pub(crate) use jeeves_runtime::turn_attachments as attachments;
pub(crate) use jeeves_runtime::turn_capability as capability;
pub(crate) use jeeves_runtime::turn_history as history;
pub(crate) use jeeves_runtime::turn_title as title;
pub(crate) use prompt::build_system;
pub(crate) use prompt::capability_note;
pub(crate) use prompt::load_soul;
pub(crate) use prompt::thin_soul_for;

#[cfg(test)]
#[path = "turn/plan_tests.rs"]
mod plan_tests;
use jeeves_harness::planning::load_plan;

pub(crate) use jeeves_runtime::turn_failure as failure;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod operations_tests;
