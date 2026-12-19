use agent_kernel::{Agent, Environment, Error, Model, Status, Usage};
use agent_protocol::Goal;

pub struct Outcome {
    pub status: Status,
    pub answer: Option<String>,
    pub usage: Vec<Usage>,
}

impl Outcome {
    pub fn from_agent<M: Model, E: Environment>(agent: &Agent<M, E>) -> Self {
        Self {
            status: agent.status(),
            answer: agent.answer().map(str::to_owned),
            usage: agent.usage().to_vec(),
        }
    }
}

/// One in-memory execution. Durable hosts supply the same goal to a leased execution.
pub async fn run<M: Model, E: Environment>(
    model: M,
    env: E,
    goal: &Goal,
) -> Result<Outcome, Error<M::Error>> {
    if goal.validate().is_err() {
        return Err(Error::InvalidInput);
    }
    let mut agent = Agent::new(model, env, &goal.text);
    agent.run().await?;
    Ok(Outcome::from_agent(&agent))
}
