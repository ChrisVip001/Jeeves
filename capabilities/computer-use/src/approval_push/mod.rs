//! A push wakes the cockpit. Only its authenticated operator can view or answer the live question;
//! That review RPC lives with device pairing in the JSON-RPC host.
mod delivery;
mod subscription;
pub mod wire;
pub use delivery::notify;

use jeeves_protocol::{ApprovalNoticeParams, ApprovalRequestedNotification, ErrorObject};
use sqlx::SqlitePool;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// The credential backend push subscriptions are stored in.
pub type Secrets = Arc<Mutex<jeeves_config::models::SecretStore>>;

/// The live approval questions, as the host that owns them can show them.
pub trait LiveApprovals: Send + Sync {
    /// The question `request_id` of turn `turn_id`, while it still waits for an answer.
    fn question(
        &self,
        turn_id: &str,
        request_id: &str,
    ) -> Result<Option<ApprovalRequestedNotification>, ErrorObject>;
}

/// The push transport's whole world: the store, the credential backend, the live questions and the
/// contact announced at boot. The approval bridge and the device RPCs share this handle instead of
/// the `Server`.
#[derive(Clone)]
pub struct PushHost {
    pool: SqlitePool,
    home: PathBuf,
    contact: Option<String>,
    secrets: Secrets,
    approvals: Arc<dyn LiveApprovals>,
}

impl PushHost {
    pub fn new(
        pool: SqlitePool,
        home: PathBuf,
        contact: Option<String>,
        secrets: Secrets,
        approvals: Arc<dyn LiveApprovals>,
    ) -> Self {
        Self {
            pool,
            home,
            contact,
            secrets,
            approvals,
        }
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// The live question a locator names, while its version is still the one the device saw.
    pub fn live(
        &self,
        p: &ApprovalNoticeParams,
    ) -> Result<Option<ApprovalRequestedNotification>, ErrorObject> {
        Ok(self
            .approvals
            .question(&p.turn_id, &p.approval_request_id)?
            .filter(|ask| ask.version == p.approval_version))
    }
}

#[cfg(feature = "test-support")]
impl PushHost {
    /// Announce a push contact after boot, as a later `web_push_contact` setting would.
    pub fn set_contact(&mut self, contact: Option<String>) {
        self.contact = contact;
    }
}

/// The secret-store slot of a device grant's push subscription.
#[cfg(feature = "test-support")]
pub fn subscription_slot(grant: &str, sequence: i32) -> String {
    subscription::slot(grant, sequence)
}
