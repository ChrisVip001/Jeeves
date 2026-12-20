//! Versioned owner request shared by execution, recovery and delegation.
use serde::{Deserialize, Serialize};
use std::io;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Goal {
    pub id: String,
    pub revision: u64,
    pub owner: String,
    pub text: String,
}

impl Goal {
    pub fn new(id: &str, revision: u64, owner: &str, text: &str) -> io::Result<Self> {
        let goal = Self {
            id: id.into(),
            revision,
            owner: owner.into(),
            text: text.into(),
        };
        goal.validate()?;
        Ok(goal)
    }
    pub fn validate(&self) -> io::Result<()> {
        if self.revision == 0
            || [&self.id, &self.owner, &self.text]
                .iter()
                .any(|s| s.trim().is_empty())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "incomplete goal",
            ));
        }
        Ok(())
    }
}
