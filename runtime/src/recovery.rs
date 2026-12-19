//! Persist complete model decisions before dispatch. The host revalidates the
//! route, authority and environment version on each restart. No model credentials
//! are part of the context. Its contents require the same protection as the task.
use crate::{Intent, Journal, Lease, Outcome, Receipt, Scope};
use agent_kernel::{Agent, Dispatch, Environment, Error, Model, Observation, Status};
use agent_protocol::Goal;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::io;

pub trait Recoverable: Environment {
    /// Version of all data the next action will see, including its backend binding.
    fn version(&self) -> io::Result<String>;
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Checkpoint {
    schema: u8,
    pub(crate) sequence: u64,
    goal: Goal,
    route: String,
    version: String,
    #[serde(alias = "context")]
    agent_state: Option<Value>,
    completed: Vec<Observation>,
    pub(crate) pending: Option<(Intent, String)>,
    reconciled: Vec<Receipt>,
    #[serde(default)]
    continued: bool,
}

fn denied() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}

impl Checkpoint {
    pub(crate) fn verify(&self, goal: &Goal, route: &str, version: &str) -> io::Result<()> {
        if self.schema != 1 || &self.goal != goal || self.route != route || self.version != version
        {
            return Err(denied());
        }
        if self.pending.is_some() {
            return Err(io::Error::other(
                "unconfirmed effect requires reconciliation",
            ));
        }
        Ok(())
    }
}

impl Journal {
    /// Creation is explicit. A missing checkpoint must never become a fresh run on resume.
    pub fn start(
        &self,
        scope: &Scope,
        goal: &Goal,
        route: &str,
        version: &str,
    ) -> io::Result<Lease<'_>> {
        goal.validate()?;
        if goal.id != scope.goal_id
            || goal.owner != scope.owner
            || goal.revision != scope.goal_revision
            || route.trim().is_empty()
            || version.trim().is_empty()
        {
            return Err(denied());
        }
        self.initialize(
            scope,
            &[],
            Some(Checkpoint {
                schema: 1,
                sequence: 0,
                goal: goal.clone(),
                route: route.into(),
                version: version.into(),
                agent_state: None,
                completed: vec![],
                pending: None,
                reconciled: vec![],
                continued: false,
            }),
            &[],
        )
    }
}

impl Lease<'_> {
    /// Attach one explicitly authorized follow-up to a settled checkpoint.
    /// Reopening the same checkpoint after a crash cannot enqueue it again.
    pub fn follow_up<S: Serialize + DeserializeOwned>(&self, input: S) -> io::Result<bool> {
        let mut cp = self.checkpoint()?;
        if cp.continued || cp.pending.is_some() || !cp.completed.is_empty() {
            return Ok(false);
        }
        let mut state: agent_kernel::AgentState<S> =
            serde_json::from_value(cp.agent_state.take().ok_or_else(denied)?)?;
        if !state.valid_history() || !state.follow_up(input) {
            return Ok(false);
        }
        cp.agent_state = Some(serde_json::to_value(state)?);
        cp.continued = true;
        self.save(&mut cp)?;
        Ok(true)
    }

    pub fn unresolved(&self) -> io::Result<Option<Intent>> {
        Ok(self.checkpoint()?.pending.map(|(intent, _)| intent))
    }

    /// The trusted receiver must attest to the original intent and post-action version.
    /// A timeout, a different model call, or a missing process never authorizes replay.
    pub fn reconcile(
        &mut self,
        receipt: Receipt,
        result: Observation,
        version: &str,
    ) -> io::Result<()> {
        let _guard = self.fence()?;
        let mut cp = self.checkpoint()?;
        let (op, id) = cp.pending.take().ok_or_else(denied)?;
        if receipt.intent != op
            || result.id != id
            || receipt.evidence.trim().is_empty()
            || version.trim().is_empty()
        {
            return Err(denied());
        }
        cp.version = version.into();
        cp.completed.push(result);
        cp.reconciled.push(receipt);
        self.save(&mut cp)
    }

    /// Run with serialized effects. Each call has its own durable attempt marker,
    /// so recovering part of a multi-call reply never reissues a completed call.
    pub async fn drive<M: Model, E: Recoverable>(
        &mut self,
        model: M,
        environment: E,
        goal: &Goal,
        route: &str,
    ) -> io::Result<Result<Outcome, Error<M::Error>>>
    where
        M::State: Serialize + DeserializeOwned,
    {
        let mut cp = self.checkpoint()?;
        if cp.schema != 1 || &cp.goal != goal || cp.route != route {
            return Err(denied());
        }
        let mut agent = match cp.agent_state.as_ref() {
            Some(state) => Agent::from_state(
                model,
                environment,
                &goal.text,
                serde_json::from_value(state.clone())?,
            ),
            None => Agent::new(model, environment, &goal.text),
        };
        if !agent.state().valid_history()
            || (agent.status() != Status::Cancelled
                && !agent.state().matches_completed(&cp.completed))
            || cp.pending.as_ref().is_some_and(|(_, id)| {
                agent
                    .pending()
                    .and_then(|calls| calls.get(cp.completed.len()))
                    .is_none_or(|call| call.id != *id)
            })
        {
            return Err(denied());
        }
        loop {
            self.access(|_| Ok(()))?;
            if cp.pending.is_some() {
                return Ok(Ok(Outcome::from_agent(&agent)));
            }
            if agent.environment().version()? != cp.version {
                return Err(io::Error::other("environment version changed"));
            }
            match agent.status() {
                Status::Ready => {
                    if agent.collect_input() {
                        cp.agent_state = Some(serde_json::to_value(agent.state())?);
                        self.save(&mut cp)?;
                    }
                    if let Err(e) = agent.decide().await {
                        return Ok(Err(e));
                    }
                }
                Status::Waiting => {
                    let (environment, calls) = agent.pending_group().unwrap();
                    if let Some(call) = calls.get(cp.completed.len()) {
                        let _guard = self.fence()?;
                        if !environment.accepts(&call.arguments)
                            || environment.action().is_none_or(|a| a.name != call.name)
                        {
                            return Err(denied());
                        }
                        let bytes = serde_json::to_vec(&(&cp.goal, &cp.route, &cp.version, call))?;
                        let intent = self.access(|s| {
                            Ok(s.intent(&format!("{}:{}", s.run, cp.sequence), &call.name, &bytes))
                        })?;
                        cp.pending = Some((intent, call.id.clone()));
                        self.save(&mut cp)?;
                        match environment.dispatch(std::slice::from_ref(call)).await {
                            Dispatch::Complete(mut results)
                                if results.len() == 1 && call.matches(&results[0]) =>
                            {
                                cp.completed.push(results.pop().unwrap());
                                cp.version = environment.version()?;
                                cp.pending = None;
                                self.save(&mut cp)?;
                                continue;
                            }
                            Dispatch::Cancelled => {
                                cp.pending = None;
                                if let Err(e) = agent.accept(Dispatch::Cancelled) {
                                    return Ok(Err(e));
                                }
                            }
                            _ => return Ok(Ok(Outcome::from_agent(&agent))),
                        }
                    } else if let Err(e) = agent.resolve(std::mem::take(&mut cp.completed)) {
                        return Ok(Err(e));
                    }
                }
                _ => return Ok(Ok(Outcome::from_agent(&agent))),
            }
            cp.agent_state = Some(serde_json::to_value(agent.state())?);
            self.save(&mut cp)?;
        }
    }
}
