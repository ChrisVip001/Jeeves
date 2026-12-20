//! The local account owns commitments, schedules, preferences and follow-ups.
//! The host supplies authenticated identities, observations and UTC minutes.
mod schedule;
pub(crate) mod tasks;
pub mod work;
use crate::identity::Principal;
use crate::task::Task;
use crate::workbench::GeneralHost;

pub use crate::memory::{Preference, Share};
pub use jeeves_runtime::scheduler::Policy;
use jeeves_runtime::{Store, scheduler};
pub use schedule::{Commitment, Follow, Receipt, Skill, Status, Trigger};
use serde::{Deserialize, Serialize};

use std::collections::BTreeMap;
use std::io::{self, Error, ErrorKind};
use std::path::{Path, PathBuf};

pub(crate) enum Refresh<'a> {
    None,
    Item(&'a str),
    LiveSkill(&'a str),
    All,
}

pub struct Account {
    owner: String,
    store: Store<Overview>,
}

/// Owner-only snapshot. Shared readers receive only the explicitly granted value.
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Overview {
    owner: String,
    pub(crate) now: i64,
    pub preferences: BTreeMap<String, Preference>,
    pub shares: BTreeMap<String, Share>,
    pub policy: Policy,
    #[serde(default)]
    pub policy_revision: u64,
    pub skills: BTreeMap<String, Skill>,
    pub commitments: BTreeMap<String, Commitment>,
    pub inbox: Vec<Receipt>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub work: BTreeMap<String, work::Work>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) tasks: BTreeMap<String, Task>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    task_devices: BTreeMap<String, tasks::TaskDevice>,
}

pub(crate) fn invalid(message: &str) -> Error {
    Error::new(ErrorKind::InvalidInput, message)
}

pub(crate) fn denied() -> Error {
    Error::new(ErrorKind::PermissionDenied, "outside current grant")
}

pub(crate) fn required(value: &str) -> io::Result<String> {
    if value.trim().is_empty() {
        return Err(invalid("empty field"));
    }
    Ok(value.to_owned())
}

impl Account {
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

    pub(crate) fn change(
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

    pub fn inbox(&self) -> io::Result<Vec<Receipt>> {
        Ok(self.view()?.inbox)
    }
}

impl GeneralHost {
    fn account_path(&self) -> PathBuf {
        self.home().join("personal/account.json")
    }

    pub(crate) fn have_work(&self) -> io::Result<bool> {
        let path = self.account_path();
        Ok(path.try_exists()? || path.with_added_extension("lock").try_exists()?)
    }

    pub(crate) fn owner_account(&self) -> io::Result<Account> {
        Account::open(self.account_path(), Principal::local().owner())
    }
}
