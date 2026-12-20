use super::{Call, Exchange, Observation, Reply, Status, Usage};
#[derive(Clone)]
#[cfg_attr(feature = "snapshot", derive(serde::Serialize, serde::Deserialize))]
pub(crate) enum Phase<S> {
    Ready,
    Waiting(Reply<S>),
    Answered(String),
    Cancelled,
    NoText,
}

/// All in-memory state of one model loop. No session, permissions or I/O.
#[derive(Clone)]
#[cfg_attr(feature = "snapshot", derive(serde::Serialize, serde::Deserialize))]
pub struct AgentState<S> {
    pub(crate) history: Vec<Exchange<S>>,
    pub(crate) phase: Phase<S>,
    pub(crate) usage: Vec<Usage>,
}

impl<S> AgentState<S> {
    pub fn status(&self) -> Status {
        match self.phase {
            Phase::Ready => Status::Ready,
            Phase::Waiting(_) => Status::Waiting,
            Phase::Answered(_) => Status::Answered,
            Phase::Cancelled => Status::Cancelled,
            Phase::NoText => Status::NoText,
        }
    }

    pub fn history(&self) -> &[Exchange<S>] {
        &self.history
    }

    /// Attachment storage may transform opaque provider state, never IDs or receipts.
    pub fn model_states_mut(&mut self) -> impl Iterator<Item = &mut S> {
        self.history.iter_mut().map(|e| &mut e.reply.state)
    }

    /// Use at import boundaries. Pending calls have no observations yet.
    pub fn valid_history(&self) -> bool {
        if let Phase::Waiting(reply) = &self.phase
            && (reply.calls.is_empty() || !Call::well_formed(&reply.calls))
        {
            return false;
        }
        self.history.iter().all(|e| {
            Call::well_formed(&e.reply.calls) && Call::paired(&e.reply.calls, &e.observations)
        })
    }

    /// Check the ordered part of a group that a durable host already executed.
    /// A mismatch must stop recovery before any remaining call is dispatched.
    pub fn matches_completed(&self, completed: &[Observation]) -> bool {
        match &self.phase {
            Phase::Waiting(reply) => reply
                .calls
                .get(..completed.len())
                .is_some_and(|calls| Call::paired(calls, completed)),
            _ => completed.is_empty(),
        }
    }

    /// Replace content of a settled exchange without changing its call identities.
    pub fn replace_exchange(&mut self, index: usize, edit: Exchange<S>) -> bool {
        if self.status() == Status::Waiting {
            return false;
        }
        let Some(original) = self.history.get_mut(index) else {
            return false;
        };
        if !Call::well_formed(&edit.reply.calls)
            || !Call::paired(&edit.reply.calls, &edit.observations)
            || !Call::paired(&original.reply.calls, &edit.observations)
            || original
                .reply
                .calls
                .iter()
                .zip(&edit.reply.calls)
                .any(|(a, b)| a.name != b.name)
        {
            return false;
        }
        *original = edit;
        true
    }

    /// Validate every index before removing any complete exchanges.
    pub fn drop_exchanges(&mut self, mut indices: Vec<usize>) -> bool {
        if self.status() == Status::Waiting || indices.iter().any(|i| *i >= self.history.len()) {
            return false;
        }
        indices.sort_unstable();
        indices.dedup();
        let mut removed = indices.into_iter().peekable();
        let mut index = 0;
        self.history.retain(|_| {
            let keep = removed.next_if_eq(&index).is_none();
            index += 1;
            keep
        });
        true
    }

    /// A checkpoint can share an immutable prefix with a later state.
    pub fn without_history(&self) -> Self
    where
        S: Clone,
    {
        Self {
            history: vec![],
            phase: self.phase.clone(),
            usage: self.usage.clone(),
        }
    }

    pub fn restore_prefix(&mut self, source: &Self, len: usize) -> bool
    where
        S: Clone,
    {
        if !self.history.is_empty() || self.status() == Status::Waiting {
            return false;
        }
        let Some(prefix) = source.history.get(..len) else {
            return false;
        };
        self.history.extend_from_slice(prefix);
        true
    }

    /// A trusted host may continue a settled turn, never skip pending effects.
    pub fn follow_up(&mut self, input: S) -> bool {
        if !matches!(self.phase, Phase::Answered(_) | Phase::NoText) {
            return false;
        }
        self.phase = Phase::Ready;
        self.append_input(input)
    }

    /// Explicit new input after a settled or interrupted decision. An
    /// unconfirmed tool group still requires separate reconciliation.
    pub fn resume_with(&mut self, input: S) -> bool {
        if matches!(self.phase, Phase::Waiting(_)) {
            return false;
        }
        self.usage.clear();
        self.phase = Phase::Ready;
        self.append_input(input)
    }

    /// Record explicit user input without starting a new inference or clearing usage.
    pub fn append_input(&mut self, state: S) -> bool {
        if self.status() == Status::Waiting {
            return false;
        }
        self.history.push(Exchange {
            reply: Reply {
                text: String::new(),
                calls: vec![],
                state,
                usage: Usage::default(),
            },
            observations: vec![],
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Agent, Call, Dispatch, Error, Model, Observation, Request, Status};

    struct NoInference;
    impl Model for NoInference {
        type Error = ();
        type State = ();
        async fn complete(&mut self, _: Request<'_, ()>) -> Result<Reply<()>, ()> {
            panic!("a waiting group cannot trigger inference");
        }
    }

    #[tokio::test]
    async fn waiting_requires_exact_receipts_before_new_input_or_compaction() {
        let mut state = AgentState {
            history: vec![],
            usage: vec![Usage::default()],
            phase: Phase::Waiting(Reply {
                text: String::new(),
                state: (),
                usage: Usage::default(),
                calls: ["a", "b"]
                    .map(|id| Call {
                        id: id.into(),
                        name: "action".into(),
                        arguments: serde_json::json!({}),
                    })
                    .to_vec(),
            }),
        };
        assert!(!state.resume_with(()));
        assert!(!state.append_input(()));
        assert!(!state.drop_exchanges(vec![]));
        assert!(state.valid_history());
        let mut agent = Agent::from_state(NoInference, (), "task", state);
        assert_eq!(agent.decide().await, Ok(Status::Waiting));
        assert!(agent.replace_prefix(0, "summary".into()).is_none());
        let receipt = |id: &str| Observation {
            id: id.into(),
            output: id.into(),
        };
        assert!(agent.state().matches_completed(&[receipt("a")]));
        assert!(!agent.state().matches_completed(&[receipt("b")]));
        assert!(
            !agent
                .state()
                .matches_completed(&[receipt("a"), receipt("b"), receipt("c")])
        );
        for batch in [
            vec![receipt("a")],
            vec![receipt("a"), receipt("a")],
            vec![receipt("a"), receipt("other")],
        ] {
            assert_eq!(
                agent.accept(Dispatch::Complete(batch)),
                Err(Error::InvalidResults)
            );
            assert_eq!(agent.status(), Status::Waiting);
        }
        assert_eq!(
            agent.accept(Dispatch::Complete(vec![receipt("b"), receipt("a")])),
            Ok(Status::Ready)
        );
        assert_eq!(agent.state().history[0].observations[0].id, "a");
        assert!(agent.replace_prefix(2, "summary".into()).is_none());
        assert!(agent.replace_prefix(0, "summary".into()).is_some());
        let mut state = agent.into_state();
        assert!(state.valid_history());
        assert!(!state.matches_completed(&[receipt("a")]));
        let mut renamed = state.history()[0].clone();
        renamed.reply.calls[0].name = "other".to_owned();
        assert!(!state.replace_exchange(0, renamed));
        let mut bad = state.history()[0].clone();
        bad.observations[1].id = "a".into();
        assert!(!state.replace_exchange(0, bad));
        assert!(state.valid_history());
        let mut head = state.without_history();
        assert!(!head.restore_prefix(&state, 2));
        assert!(head.restore_prefix(&state, 1));
        assert!(!head.drop_exchanges(vec![0, 1]));
        assert_eq!(head.history().len(), 1);
        assert!(head.drop_exchanges(vec![0, 0]));
        assert!(head.history().is_empty());
        assert!(state.resume_with(()));
        assert_eq!(state.history.len(), 2);
        assert!(state.usage.is_empty());
    }
}
