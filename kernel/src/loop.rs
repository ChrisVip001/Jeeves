use super::{Call, Dispatch, Environment, Exchange, Model, Observation, Request, Usage};
use crate::state::{AgentState, Phase};
use std::collections::{HashMap, HashSet};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Ready,
    Waiting,
    Answered,
    Cancelled,
    /// Provider completed after tool results without a textual answer.
    NoText,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Error<E> {
    InvalidInput,
    Model(E),
    EmptyReply,
    InvalidCall,
    InvalidResults,
    NotWaiting,
}
/// Owns one prompt and its continuations. A new run starts with empty history.
pub struct Agent<M: Model, E> {
    model: M,
    environment: E,
    prompt: String,
    state: AgentState<M::State>,
}
impl<M: Model, E: Environment> Agent<M, E> {
    pub fn new(model: M, environment: E, prompt: impl Into<String>) -> Self {
        Self::from_state(
            model,
            environment,
            prompt,
            AgentState {
                history: Vec::new(),
                phase: Phase::Ready,
                usage: Vec::new(),
            },
        )
    }
    pub fn state(&self) -> &AgentState<M::State> {
        &self.state
    }
    pub fn into_state(self) -> AgentState<M::State> {
        self.state
    }
    pub fn environment(&self) -> &E {
        &self.environment
    }
    /// Only restore a trusted state from the same run, model and environment.
    pub fn from_state(
        model: M,
        environment: E,
        prompt: impl Into<String>,
        state: AgentState<M::State>,
    ) -> Self {
        Self {
            model,
            environment,
            prompt: prompt.into(),
            state,
        }
    }
    pub fn status(&self) -> Status {
        match self.state.phase {
            Phase::Ready => Status::Ready,
            Phase::Waiting(_) => Status::Waiting,
            Phase::Answered(_) => Status::Answered,
            Phase::Cancelled => Status::Cancelled,
            Phase::NoText => Status::NoText,
        }
    }
    pub fn answer(&self) -> Option<&str> {
        match &self.state.phase {
            Phase::Answered(text) => Some(text),
            _ => None,
        }
    }
    pub fn usage(&self) -> &[Usage] {
        &self.state.usage
    }
    /// Replace a summarized prefix only at a decision boundary. Current
    /// exchanges, including tool receipts and queued input, stay paired.
    /// The host can update prompt-specific model inputs at the same boundary.
    pub fn replace_prefix(&mut self, count: usize, prompt: String) -> Option<&mut M> {
        if self.status() != Status::Ready || count > self.state.history.len() {
            return None;
        }
        self.state.history.drain(..count);
        self.prompt = prompt;
        Some(&mut self.model)
    }

    pub fn pending(&self) -> Option<&[Call]> {
        match &self.state.phase {
            Phase::Waiting(reply) => Some(&reply.calls),
            _ => None,
        }
    }
    /// Stop before the next decision. In-flight effects require reconciliation first.
    pub fn cancel(&mut self) -> Status {
        if matches!(self.state.phase, Phase::Ready) {
            self.state.phase = Phase::Cancelled;
        }
        self.status()
    }
    pub async fn run(&mut self) -> Result<Status, Error<M::Error>> {
        while self.status() == Status::Ready {
            self.step().await?;
        }
        Ok(self.status())
    }
    /// Durable hosts checkpoint newly accepted input before starting inference.
    pub fn collect_input(&mut self) -> bool {
        if self.status() != Status::Ready {
            return false;
        }
        let Some(input) = self.model.take_input() else {
            return false;
        };
        self.state.input(input);
        true
    }
    /// One complete model decision. Hosts can stop or checkpoint between steps.
    pub async fn step(&mut self) -> Result<Status, Error<M::Error>> {
        self.collect_input();
        if self.status() == Status::Ready
            && self.decide().await? == Status::Waiting
            && let Some((environment, calls)) = self.pending_group()
        {
            let dispatch = environment.dispatch(calls).await;
            self.accept(dispatch)?;
        }
        Ok(self.status())
    }
    /// One validated decision without dispatch. The host can persist it before any effects.
    pub async fn decide(&mut self) -> Result<Status, Error<M::Error>> {
        if self.status() != Status::Ready {
            return Ok(self.status());
        }
        let env = &self.environment;
        let action = env.action();
        let request = Request {
            prompt: &self.prompt,
            history: &self.state.history,
            action: action.as_ref(),
            images: &[],
        };
        let reply = self.model.complete(request).await.map_err(Error::Model)?;
        self.state.usage.push(reply.usage);
        if reply.calls.is_empty() {
            self.state.phase = match reply.text.trim().is_empty() {
                false => Phase::Answered(reply.text.clone()),
                true if self.state.usage.len() == 1 => return Err(Error::EmptyReply),
                true => Phase::NoText,
            };
            self.state.history.push(Exchange {
                reply,
                observations: vec![],
            });
            return Ok(self.status());
        }
        let action = action.as_ref().ok_or(Error::InvalidCall)?;
        let mut ids = HashSet::new();
        for call in &reply.calls {
            if call.name != action.name
                || call.id.trim().is_empty()
                || (reply.calls.len() > 1 && !ids.insert(&call.id))
                || !call.arguments.is_object()
            {
                return Err(Error::InvalidCall);
            }
            if !env.accepts(&call.arguments) {
                if reply.calls.len() != 1 {
                    return Err(Error::InvalidCall);
                }
                let previous = self
                    .state
                    .history
                    .last()
                    .map_or(&[][..], |e| &e.reply.calls);
                let message = env.argument_error(previous).ok_or(Error::InvalidCall)?;
                let rejected = Observation {
                    id: call.id.clone(),
                    output: message.into(),
                };
                self.state.history.push(Exchange {
                    reply,
                    observations: vec![rejected],
                });
                return Ok(Status::Ready);
            }
        }
        // Store before awaiting. Even dropping this future cannot resend a partial group.
        self.state.phase = Phase::Waiting(reply);
        Ok(self.status())
    }
    pub fn pending_group(&mut self) -> Option<(&mut E, &[Call])> {
        match &self.state.phase {
            Phase::Waiting(group) => Some((&mut self.environment, &group.calls)),
            _ => None,
        }
    }
    pub fn accept(&mut self, result: Dispatch) -> Result<Status, Error<M::Error>> {
        if self.status() != Status::Waiting {
            return Err(Error::NotWaiting);
        }
        match result {
            Dispatch::Complete(results) => self.resolve(results)?,
            Dispatch::Pending => {}
            Dispatch::Cancelled => self.state.phase = Phase::Cancelled,
        }
        Ok(self.status())
    }
    /// Bind a complete, verified group by ID, irrespective of arrival order.
    /// A missing, repeated or foreign ID leaves the original group pending.
    pub fn resolve(&mut self, results: Vec<Observation>) -> Result<(), Error<M::Error>> {
        let calls = self.pending().ok_or(Error::NotWaiting)?;
        if calls.len() != results.len() {
            return Err(Error::InvalidResults);
        }
        // A single call and ordered batches need no index or second result buffer.
        let observations = if calls.iter().zip(&results).all(|(c, r)| c.id == r.id) {
            results
        } else {
            let mut by_id: HashMap<_, _> = results.into_iter().map(|r| (r.id, r.output)).collect();
            let mut ordered = Vec::with_capacity(calls.len());
            for call in calls {
                let (id, output) = by_id.remove_entry(&call.id).ok_or(Error::InvalidResults)?;
                ordered.push(Observation { id, output });
            }
            ordered
        };
        let Phase::Waiting(reply) = std::mem::replace(&mut self.state.phase, Phase::Ready) else {
            unreachable!()
        };
        self.state.history.push(Exchange {
            reply,
            observations,
        });
        Ok(())
    }
}
