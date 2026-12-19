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

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct CommandRecord {
    pub id: String,
    pub command: String,
    pub approved: bool,
    /// The sandbox discarded the whole candidate and verified the unchanged tree.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rolled_back: bool,
    pub before: String,
    pub after: String,
    pub status: String,
    pub output_ref: String,
    pub elapsed_ms: u64,
}

/// The owner explicitly selects records for one question. No previous turns,
/// grants, source addresses, receipt bodies or evidence are attached.
#[derive(Clone, Copy, Default)]
pub struct ContextSelection<'a> {
    pub commitment: Option<(&'a str, u64)>,
    pub preference: Option<(&'a str, u64)>,
}

/// Commands for the caller's own local account. The host supplies identity.
pub enum PersonalCommand<'a> {
    Init,
    Query,
    Next,
    Tick(i64),
    Revoke(&'a str, i64),
    Remind {
        id: &'a str,
        text: &'a str,
        source: &'a str,
        due: i64,
        now: i64,
    },
    Reschedule {
        id: &'a str,
        revision: u64,
        due: i64,
        now: i64,
    },
    Preference {
        key: &'a str,
        revision: u64,
        value: Option<(&'a str, &'a str)>,
        now: i64,
    },
}
