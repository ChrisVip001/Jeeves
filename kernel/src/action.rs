use serde_json::Value;
/// Exactly one declaration, or none for plain conversation.
pub struct Action {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[cfg_attr(feature = "snapshot", derive(serde::Serialize, serde::Deserialize))]
#[derive(Clone)]
pub struct Call {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

#[cfg_attr(feature = "snapshot", derive(serde::Serialize, serde::Deserialize))]
#[derive(Clone)]
pub struct Observation {
    pub id: String,
    pub output: String,
}

impl Call {
    pub(crate) fn well_formed(calls: &[Call]) -> bool {
        let mut ids = std::collections::HashSet::new();
        calls.iter().all(|c| {
            !c.id.trim().is_empty()
                && (calls.len() == 1 || ids.insert(&c.id))
                && c.arguments.is_object()
        })
    }

    pub fn matches(&self, receipt: &Observation) -> bool {
        self.id == receipt.id
    }

    pub(crate) fn paired(calls: &[Call], results: &[Observation]) -> bool {
        calls.len() == results.len() && calls.iter().zip(results).all(|(c, r)| c.matches(r))
    }
}

pub enum Dispatch {
    /// Include ordinary execution errors as observations for the model.
    Complete(Vec<Observation>),
    /// Await a verified result. Never retry this group implicitly.
    Pending,
    /// The environment confirms cancellation with no outstanding actions.
    Cancelled,
}

pub trait Environment {
    fn action(&self) -> Option<Action>;

    /// Check the declared schema without side effects. An invalid group is never dispatched.
    fn accepts(&self, arguments: &Value) -> bool;

    /// Opt in to paired feedback for rejected arguments. No call in the group executes.
    fn argument_error(&self, _previous: &[Call]) -> Option<&'static str> {
        None
    }

    /// Enforce authorization at execution time. Concurrency is the environment's decision.
    fn dispatch(&mut self, calls: &[Call]) -> impl Future<Output = Dispatch> + Send;
}

/// The empty environment cannot grant an action.
impl Environment for () {
    fn action(&self) -> Option<Action> {
        None
    }
    fn accepts(&self, _: &Value) -> bool {
        false
    }
    async fn dispatch(&mut self, _: &[Call]) -> Dispatch {
        Dispatch::Cancelled
    }
}
