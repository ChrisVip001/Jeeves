//! Zero-IO Domain Kernel: core execution entities, strategy contracts, admission slots, evidence, schedule, and tool port.
pub mod domain;
pub mod evidence;
pub mod schedule;
pub mod tool_port;
pub use tool_port::ToolSchema;
pub mod effect;
pub mod lifecycle;
pub mod strategy;
pub mod workflow;

/// The logical step and zero-based proposal ordinal inside one execution round.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OperationPosition {
    pub step: i32,
    pub ordinal: usize,
}

impl OperationPosition {
    pub fn key(self) -> String {
        format!("step:{}:{}", self.step, self.ordinal)
    }
}

use std::collections::HashMap;

#[derive(Debug, PartialEq, Eq)]
pub enum AdmissionError {
    SessionBusy(String),
    DuplicateTurn(String),
    AtCapacity { running: usize, limit: usize },
    Draining,
}

impl std::fmt::Display for AdmissionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SessionBusy(holder) => {
                write!(f, "A turn is already running in this session ({holder})")
            }
            Self::DuplicateTurn(id) => write!(f, "Turn {id} already has an active execution"),
            Self::AtCapacity { running, limit } => {
                write!(f, "{running} turns are already running (limit {limit})")
            }
            Self::Draining => write!(f, "Engine is draining; refusing new execution admission"),
        }
    }
}

pub struct ActiveExecution<T> {
    pub session_id: String,
    pub state: T,
}

pub struct ExecutionSlots<T> {
    active: HashMap<String, ActiveExecution<T>>,
}

impl<T> Default for ExecutionSlots<T> {
    fn default() -> Self {
        Self {
            active: HashMap::new(),
        }
    }
}

impl<T> ExecutionSlots<T> {
    pub fn reserve(
        &mut self,
        turn: &str,
        session: &str,
        limit: usize,
        state: T,
    ) -> Result<(), AdmissionError> {
        if let Some((holder, _)) = self
            .active
            .iter()
            .find(|(_, item)| item.session_id == session)
        {
            return Err(AdmissionError::SessionBusy(holder.clone()));
        }
        if self.active.contains_key(turn) {
            return Err(AdmissionError::DuplicateTurn(turn.to_owned()));
        }
        if limit > 0 && self.active.len() >= limit {
            return Err(AdmissionError::AtCapacity {
                running: self.active.len(),
                limit,
            });
        }
        self.active.insert(
            turn.to_owned(),
            ActiveExecution {
                session_id: session.to_owned(),
                state,
            },
        );
        Ok(())
    }

    pub fn get(&self, turn: &str) -> Option<&ActiveExecution<T>> {
        self.active.get(turn)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &ActiveExecution<T>)> {
        self.active.iter()
    }

    pub fn release(&mut self, turn: &str) {
        self.active.remove(turn);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admission_preserves_the_original_owner_until_release() {
        let mut slots = ExecutionSlots::default();
        slots.reserve("one", "scope-a", 1, "first").unwrap();
        assert_eq!(
            slots.reserve("two", "scope-a", 1, "new"),
            Err(AdmissionError::SessionBusy("one".into()))
        );
        assert_eq!(
            slots.reserve("one", "scope-b", 0, "new"),
            Err(AdmissionError::DuplicateTurn("one".into()))
        );
        assert_eq!(
            slots.reserve("two", "scope-b", 1, "new"),
            Err(AdmissionError::AtCapacity {
                running: 1,
                limit: 1
            })
        );
        assert_eq!(slots.get("one").unwrap().state, "first");
        slots.release("one");
        slots.reserve("two", "scope-b", 1, "second").unwrap();
        assert_eq!(slots.iter().count(), 1);
    }
}
pub mod graph;
