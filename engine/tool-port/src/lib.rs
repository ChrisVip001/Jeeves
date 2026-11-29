//! The host binds authority to a turn before handing its tool interface to a strategy.
use jeeves_evidence::{ToolOutput, WebReceipt};
use jeeves_provider::ToolSchema;
use serde_json::Value;
use std::{future::Future, path::PathBuf, pin::Pin, sync::Arc};

pub type Notice = Arc<dyn Fn(&str) + Send + Sync>;
pub type Observation<'a> =
    Pin<Box<dyn Future<Output = (ToolOutput, Option<WebReceipt>)> + Send + 'a>>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Access {
    ConcurrentRead,
    ExclusiveRead,
    Mutation,
}

pub struct Invocation {
    pub id: String,
    pub name: String,
    pub input: Value,
    pub on_uncertain: Notice,
    pub on_delta: Option<Notice>,
}

pub trait Gateway: Send + Sync {
    fn schemas(&self) -> Vec<ToolSchema>;
    fn contains(&self, name: &str) -> bool;
    fn access(&self, name: &str) -> Access;
    fn invoke(&self, call: Invocation) -> Observation<'_>;
}

pub struct TurnOperations {
    pub gateway: Arc<dyn Gateway>,
    pub session_id: String,
    pub spill_dir: PathBuf,
    pub search_max: u32,
    pub on_uncertain: Option<Notice>,
}
