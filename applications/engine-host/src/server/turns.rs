//! The table of turns in flight: admission, cancellation, pause marks and the capacity signal.
//!
//! One owner for the three pieces that must agree: the slot table, the "paused rather than
//! stopped" marks, and the watch channel durable work waits on for a free slot. Approvals are
//! not here; a finished turn's approval bucket is dropped by the caller.
use crate::ActiveTurn;
use jeeves_engine::{AdmissionError, ExecutionSlots};
use jeeves_loop::{Interrupt, Steering};
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

pub type LiveTurn = (Arc<Interrupt>, Arc<Mutex<Steering>>);

/// `Clone` shares the table: every clone sees the same turns.
#[derive(Clone)]
pub struct TurnRegistry {
    slots: Arc<Mutex<ExecutionSlots<ActiveTurn>>>,
    suspending: Arc<Mutex<HashSet<String>>>,
    capacity_changed: tokio::sync::watch::Sender<()>,
}

impl TurnRegistry {
    /// `capacity_changed` is shared with the host config, which signals it when the cap changes.
    pub fn new(capacity_changed: tokio::sync::watch::Sender<()>) -> Self {
        Self {
            slots: Default::default(),
            suspending: Default::default(),
            capacity_changed,
        }
    }

    fn slots(&self) -> std::sync::MutexGuard<'_, ExecutionSlots<ActiveTurn>> {
        self.slots
            .lock()
            .expect("the turns lock should not be poisoned")
    }

    fn marks(&self) -> std::sync::MutexGuard<'_, HashSet<String>> {
        self.suspending
            .lock()
            .expect("the suspending lock should not be poisoned")
    }

    /// Take a slot: one turn per session, at most `cap` overall (0 = no cap).
    pub fn reserve(
        &self,
        turn: &str,
        session: &str,
        cap: usize,
    ) -> Result<LiveTurn, AdmissionError> {
        let interrupt = Interrupt::new();
        let steering = Steering::new();
        self.slots().reserve(
            turn,
            session,
            cap,
            ActiveTurn {
                interrupt: interrupt.clone(),
                started_at: chrono::Local::now().to_rfc3339(),
                steering: steering.clone(),
            },
        )?;
        Ok((interrupt, steering))
    }

    /// Resolves the next time a slot is released or the cap changes.
    pub fn subscribe(&self) -> tokio::sync::watch::Receiver<()> {
        self.capacity_changed.subscribe()
    }

    pub fn notify_capacity(&self) {
        self.capacity_changed.send_replace(());
    }

    /// Free the slot and drop any pause mark, then wake whoever waits for capacity.
    pub fn release(&self, turn: &str) {
        let mut slots = self.slots();
        self.marks().remove(turn);
        slots.release(turn);
        drop(slots);
        self.notify_capacity();
    }

    pub fn steering_of(&self, turn: &str) -> Option<Arc<Mutex<Steering>>> {
        self.slots().get(turn).map(|t| t.state.steering.clone())
    }

    /// Add one sentence to the turn running in this session. `None` = nothing steerable is
    /// running (channel turns are not steerable). `Some` carries the turn id and how many
    /// additions it has accepted, this one included.
    pub fn steer(&self, session: &str, message: &str) -> Option<(String, i32)> {
        let slots = self.slots();
        let (turn, active) = slots.iter().find(|(_, t)| t.session_id == session)?;
        if turn.starts_with(jeeves_protocol::CHANNEL_TURN_PREFIX) {
            return None;
        }
        let mut steering = active
            .state
            .steering
            .lock()
            .expect("the steering lock should not be poisoned");
        steering.push(message);
        Some((turn.clone(), steering.all().len() as i32))
    }

    /// The session a live turn belongs to.
    pub fn session_of(&self, turn: &str) -> Option<String> {
        self.slots().get(turn).map(|t| t.session_id.clone())
    }

    /// `(turn_id, session_id, started_at)`, oldest first, optionally for one session.
    pub fn active(&self, session: Option<&str>) -> Vec<(String, String, String)> {
        let mut rows: Vec<_> = self
            .slots()
            .iter()
            .filter(|(_, t)| session.is_none_or(|id| t.session_id == id))
            .map(|(id, t)| (id.clone(), t.session_id.clone(), t.state.started_at.clone()))
            .collect();
        rows.sort_by(|a, b| a.2.cmp(&b.2));
        rows
    }

    /// Mark the turn paused and cancel it, under the table lock so a turn that just finished
    /// cannot leave a stale mark for the next one. `false` = no such live turn.
    pub fn suspend(&self, turn: &str) -> bool {
        let slots = self.slots();
        let Some(active) = slots.get(turn) else {
            return false;
        };
        self.marks().insert(turn.to_string());
        active.state.interrupt.cancel();
        true
    }

    /// Was this turn paused rather than stopped? Consumes the mark: one verdict per turn.
    pub fn take_suspending(&self, turn: &str) -> bool {
        self.marks().remove(turn)
    }

    /// `false` = not found (already finished).
    pub fn interrupt(&self, turn: &str) -> bool {
        let found = self.slots().get(turn).map(|t| t.state.interrupt.clone());
        found.map(|interrupt| interrupt.cancel()).is_some()
    }
}

#[cfg(test)]
#[path = "turns_tests.rs"]
mod turns_tests;
