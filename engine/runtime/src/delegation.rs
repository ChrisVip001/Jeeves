//! Delegation is a subset of a host-approved run. The receiver still checks its own policy.
use serde::{Deserialize, Serialize};
use std::io;

/// The host authenticates the sender and binds a versioned input. A reference alone grants nothing.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Delegation {
    pub id: String,
    pub goal_id: String,
    pub goal_revision: u64,
    pub parent_run: String,
    pub sender: String,
    pub recipient: String,
    pub action: String,
    pub task: String,
    pub acceptance: String,
    pub input_ref: String,
    pub grant_ref: String,
    pub expires_unix: u64,
    pub reply_to: String,
}

impl Delegation {
    pub fn validate(&self) -> io::Result<()> {
        if self.goal_revision == 0
            || self.expires_unix == 0
            || self.sender == self.recipient
            || [
                &self.id,
                &self.goal_id,
                &self.parent_run,
                &self.sender,
                &self.recipient,
                &self.action,
                &self.task,
                &self.acceptance,
                &self.input_ref,
                &self.grant_ref,
                &self.reply_to,
            ]
            .iter()
            .any(|s| s.trim().is_empty())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "incomplete delegation",
            ));
        }
        Ok(())
    }
}

use super::*;

impl Run {
    pub(super) fn check_delegation(&self, d: &Delegation) -> io::Result<()> {
        let s = &self.scope;
        d.validate()?;
        if d.parent_run != s.run
            || d.goal_id != s.goal_id
            || d.goal_revision != s.goal_revision
            || d.sender != s.owner
            || d.grant_ref != s.grant
            || d.expires_unix > s.expires_unix
            || SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(Error::other)?
                .as_secs()
                >= d.expires_unix
            || self.withdrawn.contains(&d.id)
            || !(d.input_ref == s.source
                || self
                    .operations
                    .iter()
                    .any(|(op, _)| op.digest == d.input_ref && op.receiver == d.recipient))
        {
            return Err(denied());
        }
        Ok(())
    }
}

impl Journal {
    /// The host supplies the approved messages at creation. A worker may never
    /// mint another one by changing the recipient, input version or reply address.
    pub fn delegate(
        &self,
        scope: &Scope,
        operations: &[Intent],
        messages: &[Delegation],
    ) -> io::Result<Lease<'_>> {
        if messages.is_empty() {
            return Err(denied());
        }
        self.initialize(scope, operations, None, messages)
    }

    pub fn withdraw(&self, scope: &Scope, id: &str) -> io::Result<()> {
        self.0.update(|s| {
            let run = s
                .as_mut()
                .filter(|r| &r.scope == scope)
                .ok_or_else(denied)?;
            if !run.delegations.iter().any(|d| d.id == id) {
                return Err(denied());
            }
            if !run.withdrawn.iter().any(|x| x == id) {
                run.withdrawn.push(id.to_owned())
            }
            Ok(())
        })
    }
}

impl Lease<'_> {
    /// Authenticate against the exact persisted message. Do not enter this journal from the receiver.
    pub fn receive<R>(
        &self,
        request: &Delegation,
        recipient: &str,
        action: &str,
        read: impl FnOnce(&str) -> io::Result<R>,
    ) -> io::Result<R> {
        self.journal.0.inspect(|s| {
            let run = s.as_ref().ok_or_else(denied)?;
            run.check(&self.scope, self.generation)?;
            if request.recipient != recipient
                || request.action != action
                || !run.delegations.contains(request)
            {
                return Err(denied());
            }
            run.check_delegation(request)?;
            read(&request.input_ref)
        })
    }
}
