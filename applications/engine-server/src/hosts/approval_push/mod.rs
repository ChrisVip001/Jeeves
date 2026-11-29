//! A push wakes the cockpit. Only its authenticated operator can view or answer the live question;
//! that review RPC lives with device pairing in `super::devices`.
mod delivery;
mod subscription;
mod wire;
pub(crate) use delivery::notify;

use crate::{approval::Pending, models::Secrets, rpc_error::internal};
use jeeves_protocol::{ApprovalNoticeParams, ApprovalRequestedNotification, ErrorObject};
use sqlx::SqlitePool;
use std::path::PathBuf;

/// The push transport's whole world: the store, the credential backend, the live questions and the
/// contact announced at boot. The approval bridge and the device RPCs share this handle instead of
/// the `Server`.
#[derive(Clone)]
pub(crate) struct PushHost {
    pool: SqlitePool,
    home: PathBuf,
    contact: Option<String>,
    secrets: Secrets,
    approvals: Pending,
}

impl PushHost {
    pub(crate) fn new(
        pool: SqlitePool,
        home: PathBuf,
        contact: Option<String>,
        secrets: Secrets,
        approvals: Pending,
    ) -> Self {
        Self {
            pool,
            home,
            contact,
            secrets,
            approvals,
        }
    }

    pub(crate) fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// The live question a locator names, while its version is still the one the device saw.
    pub(crate) fn live(
        &self,
        p: &ApprovalNoticeParams,
    ) -> Result<Option<ApprovalRequestedNotification>, ErrorObject> {
        let pending = self
            .approvals
            .lock()
            .map_err(|_| internal("Pending approvals unavailable"))?;
        let Some(w) = pending
            .get(&p.turn_id)
            .and_then(|rows| rows.get(&p.approval_request_id))
        else {
            return Ok(None);
        };
        Ok(w.snapshot().filter(|ask| ask.version == p.approval_version))
    }
}

#[cfg(test)]
mod tests;
