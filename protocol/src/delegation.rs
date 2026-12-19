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
