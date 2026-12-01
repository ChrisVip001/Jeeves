use crate::{FollowUp, Server, approval};
use anyhow::Result;
use jeeves_loop::Steering;
use jeeves_protocol::{RememberScope, SettingsPatch};
use jeeves_runtime::approval::{ApprovalPush, ApprovalSink};
use jeeves_runtime::events::EventOutlet;
use jeeves_tools::approval::RememberTarget;
use std::sync::{Arc, Mutex};
use tokio::sync::Mutex as AsyncMutex;

/// The actor recorded when the Runtime's own human answers (no channel identity given).
pub const OWNER: &str = "owner";

use super::turns::LiveTurn;

struct RuntimeApprovalPush(Arc<crate::hosts::approval_push::PushHost>);

impl ApprovalPush for RuntimeApprovalPush {
    fn notify(&self, task: &str, row: &jeeves_state::grants::PendingRow) {
        crate::hosts::approval_push::notify(self.0.clone(), task, row);
    }
}

impl Server {
    /// The session's write-section lock — created on first use, held forever.
    /// Two hash lookups are nothing next to what the lock actually protects.
    pub fn session_write_lock(&self, session_id: &str) -> Arc<AsyncMutex<()>> {
        self.sessions.session_write_lock(session_id)
    }

    /// Dashboard read surface: the session's todo sheet. `None` = never written.
    pub fn todo_view(&self, session_id: &str) -> Option<jeeves_protocol::TodoListView> {
        self.sessions
            .todo
            .read(session_id)
            .map(|list| jeeves_protocol::TodoListView {
                revision: list.revision as i64,
                items: list
                    .items
                    .into_iter()
                    .map(|item| jeeves_protocol::TodoItemView {
                        content: item.content,
                        status: item.status.as_str().to_string(),
                    })
                    .collect(),
            })
    }

    /// This turn's approval channel. `never` mode (the default) returns `None` — nobody asks, so nobody
    /// answers, and actions requiring approval are rejected outright.
    pub fn approval_bridge(
        &self,
        turn_id: &str,
        sink: &dyn EventOutlet,
    ) -> Option<Arc<dyn jeeves_tools::approval::ApprovalBroker>> {
        let settings = self.settings();
        if settings.approval != "on-request" {
            return None;
        }
        self.approval_bridge_forced(turn_id, sink)
    }

    pub fn approval_bridge_forced(
        &self,
        turn_id: &str,
        sink: &dyn EventOutlet,
    ) -> Option<Arc<dyn jeeves_tools::approval::ApprovalBroker>> {
        let settings = self.settings();
        Some(Arc::new(approval::Bridge {
            pending: self.sessions.approvals.live_table(),
            push: settings.web_push_contact.as_ref().map(|_| {
                Arc::new(RuntimeApprovalPush(self.sessions.push.clone())) as Arc<dyn ApprovalPush>
            }),
            sink: Arc::new(sink.clone_box()) as Arc<dyn ApprovalSink>,
            turn_id: turn_id.to_string(),
            timeout_secs: settings.approval_timeout_secs,
            notify: self.host.notifier.clone(),
            logbook: self.engine.approval_log.clone(),
            grants: self.engine.grants.clone(),
            runs: self.engine.runs.clone(),
            events: self.engine.events.clone(),
            session_id: self
                .sessions
                .turns
                .session_of(turn_id)
                .unwrap_or_else(|| turn_id.to_string()),
            restored: self.sessions.approvals.restored_table(),
            resume_yes: self.sessions.approvals.resume_table(),
        }))
    }

    /// Answer one approval request. Returns `false` = too late (timed out, or that turn already ended) —
    /// tell the client honestly, so it does not believe the approval took effect.
    ///
    /// `remember` says how long the yes lasts. It is applied **before** the answer is delivered, so the
    /// tool that asked (and the next call after it) already sees the new rule — an approval that only
    /// takes effect after a restart is not what the click promised.
    pub fn answer_approval(
        &self,
        turn_id: &str,
        request_id: &str,
        approved: bool,
        remember: RememberScope,
    ) -> bool {
        self.answer_approval_as(turn_id, request_id, approved, remember, OWNER)
    }

    /// `approval/respond`: the same answer, but refused with a text error when the client answers
    /// a version of the question that is no longer current (a restart re-issued it).
    pub async fn answer_approval_checked(
        &self,
        turn_id: &str,
        request_id: &str,
        approved: bool,
        remember: RememberScope,
        version: Option<i32>,
        actor: &str,
    ) -> Result<bool, String> {
        let desk = &self.sessions.approvals;
        if let Some(sent) = version {
            desk.check_version(turn_id, request_id, sent)?;
        }
        if let Some(answered) = desk
            .answer_restored(turn_id, request_id, approved, actor)
            .await
        {
            return answered;
        }
        Ok(self.answer_approval_as(turn_id, request_id, approved, remember, actor))
    }

    /// The same answer, recording who gave it (`owner`, or a channel identity like `lark:ou_…`).
    pub fn answer_approval_as(
        &self,
        turn_id: &str,
        request_id: &str,
        approved: bool,
        remember: RememberScope,
        actor: &str,
    ) -> bool {
        let Some(waiting) = self.sessions.approvals.take_live(turn_id, request_id) else {
            return false;
        };
        if approved {
            self.remember(waiting.remember.as_ref(), remember);
        }
        waiting.tx.send((approved, actor.to_string())).is_ok()
    }

    /// Write the yes where it belongs, according to its scope.
    ///
    /// * `once` — nowhere: the next identical action asks again.
    /// * `session` — the live in-process cell only (never the disk).
    /// * `always` — the live cell **and** `settings.json`, so it survives a restart.
    ///
    /// A remembered rule is not a fence with a hole in it: `run_command` still meets hard-deny and the
    /// sandbox, and a write still has to be inside the writable boundary.
    fn remember(&self, target: Option<&RememberTarget>, scope: RememberScope) {
        let Some(target) = target else {
            return;
        };
        if scope == RememberScope::Once {
            return;
        }
        match target {
            RememberTarget::Command(command) => {
                push_unique(&self.host.exec_session_allow, command.trim().to_string());
                if scope == RememberScope::Always {
                    self.persist_exec_allow(command.trim());
                }
            }
            RememberTarget::Directory(dir) => {
                push_unique(&self.host.write_approved_dirs, dir.clone());
                if scope == RememberScope::Always {
                    self.persist_write_dir(dir);
                }
            }
        }
    }

    /// "remember this one" for a command: replace the allow table wholesale and persist into `settings.json`.
    ///
    /// What is remembered is **this command itself**, no wildcards — what the user saw and approved was
    /// it, not the whole class. The live table was already updated by `remember`, so this only has to
    /// make it survive a restart.
    fn persist_exec_allow(&self, command: &str) {
        let mut settings = self.settings();
        if settings.exec_allow.iter().any(|rule| rule == command) {
            return;
        }
        settings.exec_allow.push(command.to_string());
        let patch = SettingsPatch {
            exec_allow: Some(settings.exec_allow.clone()),
            ..Default::default()
        };
        match self.apply_config_patch(&patch) {
            Ok(_) => eprintln!(
                "(jeeves) remembered this command: {command} (written to settings.json; effective now)"
            ),
            Err(why) => eprintln!("(jeeves) could not remember this command: {why}"),
        }
    }

    /// "remember this one" for a write: remember the **directory**, never the file name.
    ///
    /// The directory is a "don't ask again" note, not a writable root — containment still decides
    /// whether a write may land there at all.
    fn persist_write_dir(&self, dir: &std::path::Path) {
        let mut settings = self.settings();
        let entry = dir.display().to_string();
        if settings
            .write_allow_dirs
            .iter()
            .any(|known| known.as_path() == dir)
        {
            return;
        }
        settings.write_allow_dirs.push(dir.to_path_buf());
        let patch = SettingsPatch {
            write_allow_dirs: Some(
                settings
                    .write_allow_dirs
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect(),
            ),
            ..Default::default()
        };
        match self.apply_config_patch(&patch) {
            Ok(_) => {
                eprintln!(
                    "(jeeves) remembered this directory: {entry} (writing here will not ask each time)"
                )
            }
            Err(why) => eprintln!("(jeeves) could not remember this directory: {why}"),
        }
    }

    /// **One driver per session.** Two turns on one session would interleave their write
    /// sections and each would see half the other's history — before 0.16 nothing stopped it.
    /// `Err` carries the turn that holds the session: the only part of the answer the caller
    /// can act on ("wait for it, or steer it").
    pub fn begin_turn(
        &self,
        turn_id: &str,
        session_id: &str,
    ) -> Result<LiveTurn, jeeves_kernel::AdmissionError> {
        if self
            .sessions
            .draining
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Err(jeeves_kernel::AdmissionError::Draining);
        }
        let cap = self
            .host
            .settings
            .read(|s| s.max_concurrent_turns.max(0) as usize);
        self.sessions.turns.reserve(turn_id, session_id, cap)
    }

    /// Durable work keeps its existing claim while waiting for an execution slot.
    pub async fn reserve_durable_turn(
        &self,
        turn: &str,
        session: &str,
    ) -> Result<LiveTurn, jeeves_kernel::AdmissionError> {
        let mut changes = self.sessions.turns.subscribe();
        loop {
            match self.begin_turn(turn, session) {
                Err(jeeves_kernel::AdmissionError::SessionBusy(holder)) if holder != turn => {
                    eprintln!("(jeeves) turn {turn} is waiting for session {session}");
                    changes.changed().await.expect("the Server owns the sender");
                }
                Err(jeeves_kernel::AdmissionError::AtCapacity { .. }) => {
                    eprintln!("(jeeves) turn {turn} is waiting for an execution slot");
                    changes.changed().await.expect("the Server owns the sender");
                }
                result => return result,
            }
        }
    }

    /// The per-tenant cap on the home directory (`JEEVES_HOME_MAX_MB`, 0 = none). Over the cap a new turn is
    /// refused; reads, exports and cleanup keep working, so the owner can always make room.
    pub async fn home_capacity(&self) -> Result<(), String> {
        let settings = self.settings();
        let (home, max_mb) = (settings.home, settings.home_max_mb);
        tokio::task::spawn_blocking(move || jeeves_workspace::quota::check(&home, max_mb))
            .await
            .unwrap_or(Ok(()))
    }

    /// The steering channel of a running turn — what `turn/start` hands to the loop and what the
    /// transcript reads afterwards (a message accepted just before the end must still be logged).
    pub fn steering_of(&self, turn_id: &str) -> Option<Arc<Mutex<Steering>>> {
        self.sessions.turns.steering_of(turn_id)
    }

    /// Add one sentence to the turn running in this session.
    ///
    /// `Err` = nothing is running (the caller should `turn/start` instead — falling through to a
    /// new turn silently would be a lie about what happened). `Ok` carries the turn id and how
    /// many additions it has accepted, this one included.
    #[allow(clippy::result_unit_err)]
    pub fn steer(&self, session_id: &str, message: &str) -> Result<(String, i32), ()> {
        let (turn_id, count) = self.sessions.turns.steer(session_id, message).ok_or(())?;
        self.withdraw_superseded_sends(&turn_id);
        Ok((turn_id, count))
    }

    pub fn withdraw_superseded_sends(&self, turn_id: &str) {
        self.sessions.approvals.withdraw_sends(turn_id);
    }

    /// Queue a message to run **after** the turn in flight (0.16 follow-up).
    ///
    /// Refused when nothing is running: "when you are done" with nothing to be done is just
    /// "now", and the caller should `turn/start` and watch its stream instead of queueing into
    /// an idle session that would never drain.
    pub async fn follow_up(&self, session_id: &str, message: &str) -> FollowUp {
        if self.active_turns(Some(session_id)).is_empty() {
            return FollowUp::Idle;
        }
        match self.engine.queue.push(session_id, message).await {
            Ok(position) => FollowUp::Queued(position as i32),
            Err(e) => FollowUp::Failed(e.to_string()),
        }
    }

    /// The turns running right now (optionally for one session), oldest first — a list that
    /// reshuffles between two polls reads as "something changed" when nothing did.
    pub fn active_turns(&self, session: Option<&str>) -> Vec<(String, String, String)> {
        self.sessions.turns.active(session)
    }

    /// Remove a turn. Once finished, there is nothing left to interrupt.
    pub fn finish_turn(&self, turn_id: &str) {
        self.sessions.turns.release(turn_id);
        self.sessions.approvals.drop_turn(turn_id);
    }

    /// A human pressed pause on the turn a task carries: mark it **and** interrupt it, in one
    /// step. The mark only lands when a live turn exists — otherwise a stale flag would make
    /// the *next* turn (a resume!) think it was paused, and finalize would keep it suspended.
    /// Returns false = no live turn (the task was idle; nothing to interrupt).
    pub fn suspend_turn(&self, turn_id: &str) -> bool {
        self.sessions.turns.suspend(turn_id)
    }

    /// Was this turn paused rather than stopped? Consumes the flag: one verdict per turn.
    pub fn take_suspending(&self, turn_id: &str) -> bool {
        self.sessions.turns.take_suspending(turn_id)
    }

    /// Interrupt a running turn. Returns false = not found (already finished).
    /// Exposed for eval: the interrupt scenario needs to flip the token mid-stream.
    pub fn interrupt_turn(&self, turn_id: &str) -> bool {
        self.sessions.turns.interrupt(turn_id)
    }

    pub async fn idle_snapshot(&self) -> Result<jeeves_protocol::IdleSnapshotView> {
        let epoch = self
            .sessions
            .drain_epoch
            .load(std::sync::atomic::Ordering::Acquire);
        let db = self.engine.runs.active_snapshot(epoch).await?;
        let live_turns = self.active_turns(None).len() as i32;
        let active_runs = db.active_runs.max(live_turns);
        Ok(jeeves_protocol::IdleSnapshotView {
            active_runs,
            pending_operations: db.pending_operations,
            active_leases: db.active_leases,
            drain_epoch: db.drain_epoch,
            idle: active_runs == 0 && db.pending_operations == 0 && db.active_leases == 0,
        })
    }

    pub async fn prepare_drain(
        &self,
        req: jeeves_protocol::PrepareDrainParams,
    ) -> Result<jeeves_protocol::DrainReceiptResponse> {
        use std::sync::atomic::Ordering;
        let current = self.sessions.drain_epoch.load(Ordering::Acquire);
        let accepted = req.epoch > current;
        if accepted {
            self.sessions
                .drain_epoch
                .store(req.epoch, Ordering::Release);
            self.sessions.draining.store(true, Ordering::Release);
        }
        let idle_snapshot = self.idle_snapshot().await?;
        Ok(jeeves_protocol::DrainReceiptResponse {
            epoch: self.sessions.drain_epoch.load(Ordering::Acquire),
            accepted,
            idle_snapshot,
        })
    }
}

/// Add `value` to a shared list unless it is already there (an approval answered twice in one turn
/// must not grow the table).
///
/// A poisoned lock is recovered rather than propagated: remembering is a convenience, and a thread
/// that panicked elsewhere must not be able to take the turn down here.
pub fn push_unique<T: PartialEq>(cell: &Mutex<Vec<T>>, value: T) {
    let mut list = match cell.lock() {
        Ok(list) => list,
        Err(poisoned) => poisoned.into_inner(),
    };
    if !list.contains(&value) {
        list.push(value);
    }
}

impl Server {
    /// Assembled from state.db. A provider-resolution failure is not fatal — record the reason and report it at turn time.
    /// Set or clear the goal on this session's task. **Only a human can reach here** — the model
    /// has no task tool, and the REPL's `/goal` is the only caller.
    ///
    /// A goal is a column on the row (`agent_tasks.goal_condition`), not a record of its own, so
    /// "set a goal" is either "create that task" or "edit it". Clearing keeps the row and its
    /// title: the task survives as a single-turn one. Returns the row as it now reads, so the
    /// caller prints what the ledger says instead of what it hoped.
    pub async fn set_task_goal(
        &self,
        session_id: &str,
        condition: Option<&str>,
    ) -> Option<jeeves_state::TaskRow> {
        let trimmed = condition.map(str::trim).filter(|text| !text.is_empty());
        let active = self.engine.tasks.active(session_id).await.ok().flatten();
        match (trimmed, active) {
            (Some(condition), None) => {
                let max_rounds = self.host.settings.read(|s| s.goal_max_rounds);
                let id = format!("task{}", chrono::Local::now().timestamp_millis());
                if let Err(e) = self
                    .engine
                    .tasks
                    .create(jeeves_state::NewTask {
                        id: &id,
                        session_id: Some(session_id),
                        title: condition,
                        goal_condition: Some(condition),
                        goal_draft: None,
                        acceptance_json: "[]",
                        budget_json: "{}",
                        cwd: None,
                        max_rounds,
                        tier: None,
                    })
                    .await
                {
                    eprintln!("(jeeves) the goal could not be turned into a task: {e}");
                    return None;
                }
            }
            (Some(condition), Some(task)) => {
                if let Err(e) = self.engine.tasks.set_goal(&task.id, Some(condition)).await {
                    eprintln!("(jeeves) the goal was not written to the task ledger: {e}");
                }
            }
            (None, Some(task)) => {
                if let Err(e) = self.engine.tasks.set_goal(&task.id, None).await {
                    eprintln!("(jeeves) clearing the goal was not written to the task ledger: {e}");
                }
            }
            (None, None) => return None,
        }
        self.engine.tasks.active(session_id).await.ok().flatten()
    }
}
