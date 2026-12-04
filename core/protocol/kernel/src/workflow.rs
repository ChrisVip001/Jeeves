//! Durable, single-owner document execution. The host serializes commands per run.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::future::Future;

pub const MAX_DOCUMENT_BYTES: usize = 64 * 1024;
pub const MAX_ATTEMPTS: usize = 6;

pub fn digest(parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part.as_bytes());
    }
    format!("{:x}", hash.finalize())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Strategy {
    Copy,
    Generate {
        model: String,
        goal: String,
    },
    React {
        profile: String,
        route: String,
        goal: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assignment {
    pub id: String,
    pub strategy: Strategy,
    pub source: String,
    pub inbox: String,
    pub destination: String,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Operation {
    pub id: String,
    pub inbox: String,
    pub destination: String,
    pub body: String,
}

impl Operation {
    pub fn digest(&self) -> String {
        digest(&[
            "deliver-v1",
            &self.id,
            &self.inbox,
            &self.destination,
            &self.body,
        ])
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub id: String,
    pub operation: String,
    pub digest: String,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    Ready,
    ModelPending,
    AwaitingApproval,
    Approved,
    Dispatched,
    Denied,
    Delivered(Receipt),
}

#[derive(Default, Debug, Serialize, Deserialize)]
enum WorkflowVersion {
    #[default]
    #[serde(rename = "document-v1")]
    DocumentV1,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Run {
    #[serde(default)]
    workflow: WorkflowVersion,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph: Option<DeliveryGraph>,
    pub execution_id: String,
    pub assignment: Assignment,
    pub revision: i64,
    pub observed_source: bool,
    pub continuation: Vec<String>,
    pub attempts: Vec<ModelAttempt>,
    pub reviews: Vec<Review>,
    pub operation: Option<Operation>,
    pub phase: Phase,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeliveryGraph {
    pub binding: String,
    pub cursor: Option<crate::domain::CheckpointEnvelope>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Review {
    pub revision: i64,
    pub digest: String,
    pub allowed: bool,
    pub decided_at: u64,
    pub valid_until: u64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ModelAttempt {
    pub decision: usize,
    pub usage: Option<Usage>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Usage {
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
}

pub enum Action {
    ReadSource { continuation: Option<String> },
    Deliver(String),
}

pub struct Decision {
    pub action: Result<Action>,
    pub usage: Usage,
}

pub type ModelDecision<'a> = std::pin::Pin<Box<dyn Future<Output = Result<Decision>> + Send + 'a>>;

pub trait Model: Sync {
    fn decide<'a>(
        &'a self,
        goal: &'a str,
        observation: Option<&'a str>,
        continuation: &'a [String],
    ) -> ModelDecision<'a>;
}

pub enum Driver<'a> {
    Deterministic(fn(&Run) -> Action),
    ReAct {
        model: &'a dyn Model,
        route: &'a str,
    },
}

pub trait Journal {
    fn save(&self, run: &Run, previous: i64) -> impl Future<Output = Result<()>>;
}

pub trait Inbox {
    fn publish(&self, op: &Operation) -> impl Future<Output = Result<()>>;
    fn receipt(&self, op: &Operation) -> impl Future<Output = Result<Option<Receipt>>>;
}

impl Run {
    pub fn new(execution_id: String, assignment: Assignment) -> Result<Self> {
        ensure!(
            !assignment.id.is_empty() && !assignment.destination.trim().is_empty(),
            "run and destination required"
        );
        ensure!(
            assignment.source.len() <= MAX_DOCUMENT_BYTES,
            "source exceeds document limit"
        );
        if assignment.strategy == Strategy::Copy {
            ensure!(
                !assignment.source.trim().is_empty(),
                "copy requires a nonempty source"
            );
        }
        if let Strategy::React { goal, .. } = &assignment.strategy {
            ensure!(!goal.trim().is_empty(), "ReAct requires an objective");
        }
        Ok(Self {
            workflow: WorkflowVersion::DocumentV1,
            graph: None,
            execution_id,
            assignment,
            revision: 0,
            observed_source: false,
            continuation: Vec::new(),
            attempts: vec![],
            reviews: vec![],
            operation: None,
            phase: Phase::Ready,
        })
    }

    pub fn prepared(&self) -> Result<&Operation> {
        self.operation
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("missing prepared delivery"))
    }

    /// Only the operator entry point supplies an approval. The displayed revision fences revocation and replay.
    pub async fn review(
        &mut self,
        journal: &impl Journal,
        revision: i64,
        token: &str,
        allow: bool,
        now: u64,
        validity_secs: u64,
    ) -> Result<()> {
        ensure!(
            self.revision == revision && self.prepared()?.digest() == token,
            "stale review or different operation"
        );
        ensure!(
            self.phase == Phase::AwaitingApproval || (!allow && self.phase == Phase::Approved),
            "operation no longer reviewable"
        );
        self.reviews.push(Review {
            revision,
            digest: token.to_owned(),
            allowed: allow,
            decided_at: now,
            valid_until: now.saturating_add(validity_secs),
        });
        self.transition(
            journal,
            if allow {
                Phase::Approved
            } else {
                Phase::Denied
            },
        )
        .await
    }

    /// Reserve a single generation against the frozen source before contacting the provider.
    pub async fn generate(
        &mut self,
        journal: &impl Journal,
        generate: impl AsyncFnOnce(&str, &str) -> Result<(String, Usage)>,
    ) -> Result<()> {
        let goal = match &self.assignment.strategy {
            Strategy::Generate { goal, .. } => goal.clone(),
            _ => anyhow::bail!("Single generation requires the generation strategy"),
        };
        ensure!(
            self.phase == Phase::Ready && self.attempts.is_empty(),
            "Generation already reserved or unavailable"
        );
        self.observed_source = true;
        self.attempts.push(ModelAttempt {
            decision: 1,
            usage: None,
        });
        self.transition(journal, Phase::ModelPending).await?;
        let (body, usage) = generate(&goal, &self.assignment.source).await?;
        self.attempts[0].usage = Some(usage);
        let phase = self.apply(Action::Deliver(body))?;
        self.transition(journal, phase).await
    }

    pub async fn retry_model(&mut self, journal: &impl Journal, revision: i64) -> Result<()> {
        ensure!(
            self.revision == revision
                && self.phase == Phase::ModelPending
                && matches!(self.assignment.strategy, Strategy::React { .. }),
            "no matching interrupted decision"
        );
        ensure!(self.attempts.len() < MAX_ATTEMPTS, "model budget exhausted");
        self.transition(journal, Phase::Ready).await
    }

    /// Resume under an exclusive owner command. The host persists this revision with the task transition.
    pub fn resume_document(&mut self, invalid_proposal: bool) -> Result<()> {
        ensure!(
            !matches!(self.assignment.strategy, Strategy::Generate { .. }),
            "Single-generation work cannot be replayed"
        );
        if self.phase == Phase::ModelPending
            || (self.phase == Phase::AwaitingApproval && invalid_proposal)
        {
            ensure!(self.attempts.len() < MAX_ATTEMPTS, "model budget exhausted");
            self.operation = None;
            self.phase = Phase::Ready;
        } else if self.phase == Phase::Approved {
            self.phase = Phase::AwaitingApproval;
        }
        self.revision += 1;
        Ok(())
    }

    async fn transition(&mut self, journal: &impl Journal, phase: Phase) -> Result<()> {
        let previous = self.revision;
        if phase == Phase::AwaitingApproval
            && let Some(graph) = &mut self.graph
        {
            graph.cursor = None;
        }
        self.phase = phase;
        self.revision += 1;
        journal.save(self, previous).await
    }

    fn apply(&mut self, action: Action) -> Result<Phase> {
        match action {
            Action::ReadSource { continuation } => {
                if let Some(message) = continuation {
                    self.continuation.push(message);
                }
                self.observed_source = true;
                Ok(Phase::Ready)
            }
            Action::Deliver(body) => {
                ensure!(
                    self.observed_source,
                    "delivery requires a source observation"
                );
                ensure!(
                    !body.trim().is_empty() && body.len() <= MAX_DOCUMENT_BYTES,
                    "invalid delivery size"
                );
                self.operation = Some(Operation {
                    id: digest(&["document-v1", &self.execution_id, "delivery", "0"]),
                    inbox: self.assignment.inbox.clone(),
                    destination: self.assignment.destination.clone(),
                    body,
                });
                Ok(Phase::AwaitingApproval)
            }
        }
    }

    async fn decide(&mut self, journal: &impl Journal, driver: &Driver<'_>) -> Result<()> {
        let phase = match (&self.assignment.strategy, driver) {
            (Strategy::Copy, Driver::Deterministic(plan)) => self.apply(plan(self))?,
            (
                Strategy::React { goal, route, .. },
                Driver::ReAct {
                    model,
                    route: actual,
                },
            ) if route == actual => {
                let goal = goal.clone();
                ensure!(self.attempts.len() < MAX_ATTEMPTS, "model budget exhausted");
                self.attempts.push(ModelAttempt {
                    decision: self.continuation.len() + 1,
                    usage: None,
                });
                self.transition(journal, Phase::ModelPending).await?;
                let decision = model
                    .decide(
                        &goal,
                        self.observed_source
                            .then_some(self.assignment.source.as_str()),
                        &self.continuation,
                    )
                    .await?;
                self.attempts.last_mut().unwrap().usage = Some(decision.usage);
                match decision.action.and_then(|action| self.apply(action)) {
                    Ok(phase) => phase,
                    Err(error) => {
                        self.transition(journal, Phase::ModelPending).await?;
                        return Err(error);
                    }
                }
            }
            _ => anyhow::bail!("strategy or model route changed since admission"),
        };
        self.transition(journal, phase).await
    }

    pub async fn reconcile(&mut self, journal: &impl Journal, inbox: &impl Inbox) -> Result<()> {
        let op = self.prepared()?;
        match inbox.receipt(op).await? {
            Some(receipt) => {
                ensure!(
                    !receipt.id.is_empty()
                        && receipt.operation == op.id
                        && receipt.digest == op.digest(),
                    "receiver evidence mismatched"
                );
                self.transition(journal, Phase::Delivered(receipt)).await
            }
            None if self.graph.is_some() => anyhow::bail!(
                "No receiver evidence for the dispatched document; reconcile the original operation"
            ),
            None => self.transition(journal, Phase::AwaitingApproval).await,
        }
    }

    /// Journal the dispatch intent before handing an approved immutable operation to its receiver.
    pub async fn publish_reviewed(
        &mut self,
        journal: &impl Journal,
        inbox: &impl Inbox,
        clock: impl Fn() -> Result<u64>,
    ) -> Result<()> {
        ensure!(
            self.phase == Phase::Approved,
            "Delivery requires a current approval"
        );
        let grant = self
            .reviews
            .last()
            .ok_or_else(|| anyhow::anyhow!("missing approval"))?;
        ensure!(
            grant.allowed
                && grant.digest == self.prepared()?.digest()
                && grant.revision + 1 == self.revision,
            "approval does not match dispatch"
        );
        let validity = grant.decided_at..grant.valid_until;
        if !validity.contains(&clock()?) {
            return self.transition(journal, Phase::AwaitingApproval).await;
        }
        let intent =
            crate::effect::DispatchIntent::record(self.transition(journal, Phase::Dispatched))
                .await?;
        if !validity.contains(&clock()?) {
            return self.transition(journal, Phase::AwaitingApproval).await;
        }
        let (sent, _) = intent.invoke(inbox.publish(self.prepared()?)).await;
        sent?;
        Ok(())
    }

    /// Drive until external input is required. Reload the durable run after any error.
    pub async fn drive(
        &mut self,
        journal: &impl Journal,
        inbox: &impl Inbox,
        driver: Option<Driver<'_>>,
        clock: impl Fn() -> Result<u64>,
    ) -> Result<()> {
        loop {
            match self.phase {
                Phase::Ready => {
                    self.decide(
                        journal,
                        driver
                            .as_ref()
                            .ok_or_else(|| anyhow::anyhow!("strategy required"))?,
                    )
                    .await?
                }
                Phase::Approved => {
                    self.publish_reviewed(journal, inbox, &clock).await?;
                    if self.phase == Phase::Dispatched {
                        return self.reconcile(journal, inbox).await;
                    }
                    return Ok(());
                }
                Phase::Dispatched => return self.reconcile(journal, inbox).await,
                _ => return Ok(()),
            }
        }
    }
}
