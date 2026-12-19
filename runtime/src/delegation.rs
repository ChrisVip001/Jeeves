//! Delegation is a subset of a host-approved run. The receiver still checks its own policy.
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
