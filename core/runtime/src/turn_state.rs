use jeeves_kernel::domain::TaskDecision;
use jeeves_loop::LoopResult;
use jeeves_provider::Resolved;

use crate::turn_history::HistoryStats;

pub struct FinishedTurn<'a> {
    pub history: HistoryStats,
    pub recovered: bool,
    pub session_id: String,
    pub turn_id: String,
    pub user_message: &'a str,
    pub resolved: &'a Resolved,
    pub result: LoopResult,
    pub route_reason: Option<String>,
    pub retries: i32,
    pub goal_status: Option<String>,
    pub goal_rounds: i32,
    pub started: std::time::Instant,
    pub run_id: Option<String>,
    pub decision: Option<TaskDecision>,
}
