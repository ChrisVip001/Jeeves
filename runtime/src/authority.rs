#[path = "delegation.rs"]
mod delegation;
use crate::{Store, recovery::Checkpoint};
use agent_protocol::Delegation;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    io::{self, Error, ErrorKind},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
/// Source and receiver identifiers are references, never bearer credentials.
#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub owner: String,
    pub run: String,
    pub goal_id: String,
    pub goal_revision: u64,
    pub source: String,
    pub grant: String,
    pub expires_unix: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Intent {
    pub id: String,
    pub receiver: String,
    pub digest: String,
}
impl Scope {
    /// Bind canonical request bytes to this owner, run, grant and target.
    pub fn intent(&self, id: &str, receiver: &str, request: &[u8]) -> Intent {
        let mut hash = Sha256::new();
        hash.update(serde_json::to_vec(&(self, id, receiver)).expect("scalar fields"));
        hash.update(request);
        Intent {
            id: id.into(),
            receiver: receiver.into(),
            digest: format!("{:x}", hash.finalize()),
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub intent: Intent,
    pub evidence: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
pub enum Phase {
    Authorized,
    Prepared,
    Unknown,
    Confirmed(Receipt),
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Run {
    scope: Scope,
    generation: u64,
    revoked: bool,
    operations: Vec<(Intent, Phase)>,
    checkpoint: Option<Checkpoint>,
    delegations: Vec<Delegation>,
    withdrawn: Vec<String>,
}
/// One immutable grant per file. Creation and takeover belong to the trusted host.
/// The host provides the original request, never an instruction from a recovered model reply.
pub struct Journal(Store<Option<Run>>);
pub struct Lease<'a> {
    journal: &'a Journal,
    generation: u64,
    scope: Scope,
}
fn denied() -> Error {
    Error::new(
        ErrorKind::PermissionDenied,
        "invalid or inactive grant, operation or executor",
    )
}
impl Journal {
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        Store::open(path).map(Self)
    }
    pub fn create(&self, scope: &Scope, operations: &[Intent]) -> io::Result<Lease<'_>> {
        self.initialize(scope, operations, None, &[])
    }
    pub(crate) fn initialize(
        &self,
        scope: &Scope,
        operations: &[Intent],
        checkpoint: Option<Checkpoint>,
        delegations: &[Delegation],
    ) -> io::Result<Lease<'_>> {
        if [
            &scope.owner,
            &scope.run,
            &scope.goal_id,
            &scope.source,
            &scope.grant,
        ]
        .iter()
        .any(|v| v.trim().is_empty())
            || scope.goal_revision == 0
            || (operations.is_empty() && checkpoint.is_none() && delegations.is_empty())
            || operations.iter().enumerate().any(|(i, op)| {
                op.receiver.trim().is_empty()
                    || op.id.trim().is_empty()
                    || op.digest.len() != 64
                    || !op.digest.bytes().all(|b| b.is_ascii_hexdigit())
                    || operations[..i].iter().any(|other| other.id == op.id)
            })
        {
            return Err(denied());
        }
        self.0.update(|state| {
            if state.is_some() {
                return Err(ErrorKind::AlreadyExists.into());
            }
            let run = Run {
                checkpoint,
                delegations: delegations.to_vec(),
                withdrawn: vec![],
                scope: scope.clone(),
                generation: 1,
                revoked: false,
                operations: operations
                    .iter()
                    .map(|op| (op.clone(), Phase::Authorized))
                    .collect(),
            };
            run.check(scope, 1)?;
            for (i, d) in delegations.iter().enumerate() {
                run.check_delegation(d)?;
                if delegations[..i].iter().any(|x| {
                    x.id == d.id
                        || (x.input_ref == d.input_ref
                            && x.recipient == d.recipient
                            && x.action == d.action)
                }) {
                    return Err(denied());
                }
            }
            *state = Some(run);
            Ok(Lease {
                journal: self,
                generation: 1,
                scope: scope.clone(),
            })
        })
    }
    /// Take over fixed operations or reconcile an uncertain effect. To claim
    /// an ordinary checkpoint use resume with the exact route and version.
    pub fn takeover(&self, scope: &Scope) -> io::Result<Lease<'_>> {
        self.claim(scope, |run| {
            if run
                .checkpoint
                .as_ref()
                .is_some_and(|cp| cp.pending.is_none())
            {
                return Err(denied());
            }
            Ok(())
        })
    }
    /// Reject mismatched resumptions before they can fence a legitimate executor.
    pub fn resume(
        &self,
        scope: &Scope,
        goal: &agent_protocol::Goal,
        route: &str,
        version: &str,
    ) -> io::Result<Lease<'_>> {
        self.claim(scope, |run| {
            run.checkpoint
                .as_ref()
                .ok_or_else(denied)?
                .verify(goal, route, version)
        })
    }
    /// Keep the host grant valid across a bounded operation such as publication.
    /// Does not issue a worker lease. Do not reenter this journal from the callback.
    pub fn with_grant<T>(&self, scope: &Scope, f: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        self.0.inspect(|s| {
            let run = s.as_ref().ok_or_else(denied)?;
            run.check(scope, run.generation)?;
            f()
        })
    }
    fn claim(
        &self,
        scope: &Scope,
        verify: impl FnOnce(&Run) -> io::Result<()>,
    ) -> io::Result<Lease<'_>> {
        let _guard = self.0.dispatch_fence()?;
        self.0.update(|s| {
            let run = s.as_mut().ok_or_else(denied)?;
            run.check(scope, run.generation)?;
            verify(run)?;
            run.generation = run.generation.checked_add(1).ok_or_else(denied)?;
            Ok(Lease {
                journal: self,
                generation: run.generation,
                scope: scope.clone(),
            })
        })
    }
    pub fn revoke(&self, scope: &Scope) -> io::Result<()> {
        self.0.update(|s| {
            let run = s
                .as_mut()
                .filter(|r| &r.scope == scope)
                .ok_or_else(denied)?;
            run.revoked = true;
            Ok(())
        })
    }
    /// Local audit only. Never fetch from the receiver via this interface.
    pub fn inspect(&self, scope: &Scope, op: &Intent) -> io::Result<Phase> {
        let run = self
            .0
            .read()?
            .filter(|r| &r.scope == scope)
            .ok_or_else(denied)?;
        run.operations
            .into_iter()
            .find(|(intent, _)| intent == op)
            .map(|(_, phase)| phase)
            .ok_or_else(denied)
    }
}
impl Run {
    fn check(&self, scope: &Scope, generation: u64) -> io::Result<()> {
        if self.revoked
            || &self.scope != scope
            || self.generation != generation
            || SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(Error::other)?
                .as_secs()
                >= self.scope.expires_unix
        {
            return Err(denied());
        }
        Ok(())
    }
}
impl Lease<'_> {
    pub(crate) fn fence(&self) -> io::Result<std::fs::File> {
        self.journal.0.dispatch_fence()
    }
    pub(crate) fn checkpoint(&self) -> io::Result<Checkpoint> {
        self.journal.0.inspect(|slot| {
            let run = slot.as_ref().ok_or_else(denied)?;
            run.check(&self.scope, self.generation)?;
            run.checkpoint.clone().ok_or_else(denied)
        })
    }
    pub(crate) fn save(&self, cp: &mut Checkpoint) -> io::Result<()> {
        self.journal.0.update(|slot| {
            let run = slot.as_mut().ok_or_else(denied)?;
            run.check(&self.scope, self.generation)?;
            if run
                .checkpoint
                .as_ref()
                .is_none_or(|old| old.sequence != cp.sequence)
            {
                return Err(denied());
            }
            cp.sequence = cp.sequence.checked_add(1).ok_or_else(denied)?;
            run.checkpoint = Some(cp.clone());
            Ok(())
        })
    }
    fn transaction<R>(
        &self,
        op: &Intent,
        f: impl FnOnce(&mut Phase) -> io::Result<R>,
    ) -> io::Result<R> {
        self.journal.0.update(|s| {
            let run = s.as_mut().ok_or_else(denied)?;
            run.check(&self.scope, self.generation)?;
            for d in run.delegations.iter().filter(|d| d.input_ref == op.digest) {
                run.check_delegation(d)?;
            }
            for (intent, phase) in &mut run.operations {
                if intent == op {
                    return f(phase);
                }
                if !matches!(phase, Phase::Confirmed(_)) {
                    break;
                }
            }
            Err(denied())
        })
    }
    /// Revalidate at the point of access. Do not export credentials to the worker.
    pub fn access<R>(&self, read: impl FnOnce(&Scope) -> io::Result<R>) -> io::Result<R> {
        self.journal.0.inspect(|s| {
            let run = s.as_ref().ok_or_else(denied)?;
            run.check(&self.scope, self.generation)?;
            read(&run.scope)
        })
    }
    pub fn prepare(&self, op: &Intent) -> io::Result<Phase> {
        self.transaction(op, |phase| {
            if *phase == Phase::Authorized {
                *phase = Phase::Prepared
            }
            Ok(phase.clone())
        })
    }
    /// Persist uncertainty before handing control to the receiver. Only the
    /// transaction that advanced Prepared may send. All others may only query.
    /// Callbacks are bounded local operations, serialized with revoke/takeover.
    pub fn resolve(
        &self,
        op: &Intent,
        send: impl FnOnce() -> io::Result<Option<Receipt>>,
        query: impl FnOnce() -> io::Result<Option<Receipt>>,
    ) -> io::Result<Phase> {
        let first = self.transaction(op, |phase| match phase {
            Phase::Prepared => {
                *phase = Phase::Unknown;
                Ok(true)
            }
            Phase::Unknown | Phase::Confirmed(_) => Ok(false),
            Phase::Authorized => Err(denied()),
        })?;
        self.transaction(op, |phase| {
            if *phase == Phase::Unknown {
                let receipt = if first { send()? } else { query()? };
                if let Some(receipt) = receipt {
                    if &receipt.intent != op || receipt.evidence.trim().is_empty() {
                        return Err(Error::new(
                            ErrorKind::InvalidData,
                            "unmatched receiver evidence",
                        ));
                    }
                    *phase = Phase::Confirmed(receipt);
                }
            }
            Ok(phase.clone())
        })
    }
}
