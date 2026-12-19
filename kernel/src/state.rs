use super::{Exchange, Reply, Usage};
#[cfg_attr(feature = "snapshot", derive(serde::Serialize, serde::Deserialize))]
pub(crate) enum Phase<S> {
    Ready,
    Waiting(Reply<S>),
    Answered(String),
    Cancelled,
    NoText,
}

/// All in-memory state of one model loop. No session, permissions or I/O.
#[cfg_attr(feature = "snapshot", derive(serde::Serialize, serde::Deserialize))]
pub struct AgentState<S> {
    pub(crate) history: Vec<Exchange<S>>,
    pub(crate) phase: Phase<S>,
    pub(crate) usage: Vec<Usage>,
}

impl<S> AgentState<S> {
    /// A trusted host may continue a settled turn, never skip pending effects.
    pub fn follow_up(&mut self, input: S) -> bool {
        if !matches!(self.phase, Phase::Answered(_) | Phase::NoText) {
            return false;
        }
        self.phase = Phase::Ready;
        self.input(input);
        true
    }

    /// Explicit new input after a settled or interrupted decision. An
    /// unconfirmed tool group still requires separate reconciliation.
    pub fn resume_with(&mut self, input: S) -> bool {
        if matches!(self.phase, Phase::Waiting(_)) {
            return false;
        }
        self.usage.clear();
        self.phase = Phase::Ready;
        self.input(input);
        true
    }

    pub(crate) fn input(&mut self, state: S) {
        self.history.push(Exchange {
            reply: Reply {
                text: String::new(),
                calls: vec![],
                state,
                usage: Usage::default(),
            },
            observations: vec![],
        });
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
        let mut agent = Agent::from_state(NoInference, (), "task", state);
        assert_eq!(agent.decide().await, Ok(Status::Waiting));
        assert!(agent.replace_prefix(0, "summary".into()).is_none());
        let receipt = |id: &str| Observation {
            id: id.into(),
            output: id.into(),
        };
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
        assert!(state.resume_with(()));
        assert_eq!(state.history.len(), 2);
        assert!(state.usage.is_empty());
    }
}
