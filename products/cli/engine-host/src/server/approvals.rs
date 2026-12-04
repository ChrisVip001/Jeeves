//! The approval desk: every question waiting for a human, live or restored after a restart.
//!
//! Three tables that must agree live here: live questions bucketed by turn, questions that
//! outlived a restart (already re-issued at a new version), and the one-time yeses given to
//! restored questions that a resumed turn consumes instead of asking again. What a yes is
//! *remembered as* (allow tables, settings.json) is not here: that belongs to the settings owner.
use jeeves_protocol::ApprovalRequestedNotification;
use jeeves_runtime::approval::{Pending, Waiting, yes_key};
use jeeves_state::grants::PendingRow;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// `Clone` shares the tables: every clone sees the same questions.
#[derive(Clone)]
pub struct ApprovalDesk {
    live: Pending,
    restored: Arc<Mutex<Vec<PendingRow>>>,
    resume_yes: Arc<Mutex<HashSet<String>>>,
    grants: jeeves_state::Grants,
}

impl ApprovalDesk {
    pub fn new(grants: jeeves_state::Grants, restored: Vec<PendingRow>) -> Self {
        Self {
            live: Default::default(),
            restored: Arc::new(Mutex::new(restored)),
            resume_yes: Default::default(),
            grants,
        }
    }

    /// The live table, for the bridge that registers questions and the push host that reads them.
    pub fn live_table(&self) -> Pending {
        self.live.clone()
    }

    pub fn restored_table(&self) -> Arc<Mutex<Vec<PendingRow>>> {
        self.restored.clone()
    }

    pub fn resume_table(&self) -> Arc<Mutex<HashSet<String>>> {
        self.resume_yes.clone()
    }

    fn live(&self) -> std::sync::MutexGuard<'_, HashMap<String, HashMap<String, Waiting>>> {
        self.live
            .lock()
            .expect("the approvals lock should not be poisoned")
    }

    fn restored(&self) -> std::sync::MutexGuard<'_, Vec<PendingRow>> {
        self.restored
            .lock()
            .expect("the restored approvals lock should not be poisoned")
    }

    /// Register a live question. The bridge does this itself; tests and fixtures use this.
    pub fn insert(&self, turn: &str, request: &str, waiting: Waiting) {
        self.live()
            .entry(turn.to_string())
            .or_default()
            .insert(request.to_string(), waiting);
    }

    /// Remove a turn's whole bucket, returning the request ids that were waiting. A finished or
    /// revoked turn's questions can never be answered, so none may linger.
    pub fn drop_turn(&self, turn: &str) -> Vec<String> {
        self.live()
            .remove(turn)
            .map(|waiting| waiting.into_keys().collect())
            .unwrap_or_default()
    }

    /// Refuse the turn's waiting `send` actions: the instruction they acted on was revised.
    pub fn withdraw_sends(&self, turn: &str) {
        let mut live = self.live();
        let Some(waiting) = live.get_mut(turn) else {
            return;
        };
        let sends: Vec<_> = waiting
            .iter()
            .filter(|(_, w)| {
                jeeves_mcp::manifest::builtin_tool_effect(&w.request.tool)
                    == Some(jeeves_protocol::ToolEffect::Send)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in sends {
            if let Some(request) = waiting.remove(&id) {
                let _ = request.tx.send((false, "task revision".into()));
            }
        }
    }

    /// Every unexpired live question with its remaining time.
    pub fn snapshots(&self) -> Vec<(ApprovalRequestedNotification, Duration)> {
        self.live()
            .values()
            .flat_map(|waiting| waiting.values())
            .filter_map(|w| Some((w.snapshot()?, w.remaining())))
            .collect()
    }

    /// The unexpired live questions of these turns, paired with the label the caller gave each turn.
    pub fn requests_for<L: Clone>(
        &self,
        turns: &[(String, L)],
    ) -> Vec<(L, ApprovalRequestedNotification)> {
        let live = self.live();
        turns
            .iter()
            .filter_map(|(turn, label)| Some((label, live.get(turn)?)))
            .flat_map(|(label, waiting)| {
                waiting
                    .values()
                    .filter_map(|w| Some((label.clone(), w.snapshot()?)))
            })
            .collect()
    }

    pub fn restored_rows(&self) -> Vec<PendingRow> {
        self.restored().clone()
    }

    /// Boot recovery settled these turns; their restored questions are moot.
    pub fn forget_restored(&self, settled: &[String]) {
        self.restored()
            .retain(|row| !settled.contains(&row.turn_id));
    }

    /// `Err` when the client answers a version that is no longer current (a restart re-issued it).
    pub fn check_version(&self, turn: &str, request: &str, sent: i32) -> Result<(), String> {
        let live = self
            .live()
            .get(turn)
            .and_then(|per_turn| per_turn.get(request))
            .map(|w| w.request.version);
        let current = live.or_else(|| {
            self.restored()
                .iter()
                .find(|r| r.turn_id == turn && r.request_id == request)
                .map(|r| r.version as i32)
        });
        match current.filter(|current| *current != sent) {
            Some(current) => Err(format!(
                "Error: this approval is now at version {current}, not {sent}; reload the pending list and answer the current question"
            )),
            None => Ok(()),
        }
    }

    /// Answer a question restored after a restart. `None` = no such restored question (the
    /// caller tries the live table). A yes is kept for the resumed turn's re-ask; a storage
    /// failure puts the row back so the question can still be answered.
    pub async fn answer_restored(
        &self,
        turn: &str,
        request: &str,
        approved: bool,
        actor: &str,
    ) -> Option<Result<bool, String>> {
        let row = {
            let mut rows = self.restored();
            let at = rows
                .iter()
                .position(|r| r.turn_id == turn && r.request_id == request)?;
            rows.remove(at)
        };
        match self.grants.decide_restored(&row, approved, actor).await {
            Ok(true) => {}
            Ok(false) => return Some(Ok(false)),
            Err(error) => {
                self.restored().push(row);
                return Some(Err(error.to_string()));
            }
        }
        if approved {
            self.resume_yes
                .lock()
                .expect("the resume yes lock should not be poisoned")
                .insert(yes_key(&row.turn_id, &row.tool, &row.args_preview));
        }
        Some(Ok(true))
    }

    /// Take a live question out of the table for answering. `None` = too late: never asked,
    /// already answered, the turn ended, or the question timed out.
    pub fn take_live(&self, turn: &str, request: &str) -> Option<Waiting> {
        let waiting = self.live().get_mut(turn)?.remove(request)?;
        (!waiting.remaining().is_zero()).then_some(waiting)
    }
}

#[cfg(test)]
#[path = "approvals_tests.rs"]
mod approvals_tests;
