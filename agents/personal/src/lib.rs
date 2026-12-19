#![cfg_attr(not(test), deny(unused_crate_dependencies))]
//! One trusted local owner per file. The host supplies authenticated identities,
//! verified event evidence and UTC minutes. Only an explicitly approved
//! question can send selected context to a model.

mod conversation;
mod memory;
mod schedule;

pub use agent_runtime::scheduler::Policy;
use agent_runtime::{Store, scheduler};
pub use conversation::{AskError, ContextSelection};
pub use memory::{Preference, Share};
pub use schedule::{Commitment, Follow, Receipt, Skill, Status, Trigger};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{self, Error, ErrorKind};
use std::path::Path;

enum Refresh<'a> {
    None,
    Item(&'a str),
    LiveSkill(&'a str),
    All,
}

pub struct Personal {
    owner: String,
    store: Store<Overview>,
}

/// Owner-only snapshot. Shared readers receive only the explicitly granted value.
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Overview {
    owner: String,
    now: i64,
    pub preferences: BTreeMap<String, Preference>,
    pub shares: BTreeMap<String, Share>,
    pub policy: Policy,
    pub skills: BTreeMap<String, Skill>,
    pub commitments: BTreeMap<String, Commitment>,
    pub inbox: Vec<Receipt>,
}

fn invalid(message: &str) -> Error {
    Error::new(ErrorKind::InvalidInput, message)
}

fn denied() -> Error {
    Error::new(ErrorKind::PermissionDenied, "outside current grant")
}

fn required(value: &str) -> io::Result<String> {
    if value.trim().is_empty() {
        return Err(invalid("empty field"));
    }
    Ok(value.to_owned())
}

impl Personal {
    pub fn owner(&self) -> &str {
        &self.owner
    }

    pub fn open(path: impl AsRef<Path>, owner: &str) -> io::Result<Self> {
        let client = Self {
            owner: required(owner)?,
            store: Store::open(path)?,
        };
        let state = client.store.read()?;
        if state.owner.is_empty() {
            client.store.update(|state| {
                if state.owner.is_empty() {
                    state.owner.clone_from(&client.owner);
                }
                client.check_owner(state)
            })?;
        } else {
            client.check_owner(&state)?;
        }
        Ok(client)
    }

    fn check_owner(&self, state: &Overview) -> io::Result<()> {
        if state.owner != self.owner {
            return Err(denied());
        }
        Ok(())
    }

    pub fn view(&self) -> io::Result<Overview> {
        let state = self.store.read()?;
        self.check_owner(&state)?;
        Ok(state)
    }

    fn change(
        &self,
        now: i64,
        scope: Refresh<'_>,
        apply: impl FnOnce(&mut Overview) -> io::Result<()>,
    ) -> io::Result<()> {
        self.store.update(|state| {
            self.check_owner(state)?;
            let advanced = now > state.now;
            scheduler::advance(&mut state.now, now)?;
            apply(state)?;
            state.refresh(scope, advanced)
        })
    }

    pub fn query(&self, id: &str) -> io::Result<Commitment> {
        self.view()?
            .commitments
            .remove(id)
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "no such commitment"))
    }

    /// Serialize a bounded local dispatch with withdrawal of this exact event.
    /// The host still checks its own operation grant and reconciles side effects.
    /// The closure must never reopen or call back into this account file.
    pub fn with_active<R>(
        &self,
        id: &str,
        revision: u64,
        source: &str,
        f: impl FnOnce() -> io::Result<R>,
    ) -> io::Result<R> {
        self.store.inspect(|state| {
            self.check_owner(state)?;
            let item = state.commitments.get(id).ok_or_else(denied)?;
            if item.revision != revision
                || item.source != source
                || item.status != Status::Waiting
                || item.revoked_at.is_some()
                || !matches!(item.trigger, Trigger::Event { confirmation: None })
            {
                return Err(denied());
            }
            f()
        })
    }

    pub fn inbox(&self) -> io::Result<Vec<Receipt>> {
        Ok(self.view()?.inbox)
    }
}
