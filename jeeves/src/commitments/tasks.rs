use super::{Account, Overview, denied, invalid};
use crate::task::{Goal, Task, TaskLink};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io;

#[derive(Serialize, Deserialize)]
pub(super) struct TaskDevice {
    task: String,
    label: String,
    expires_at: u64,
}

fn digest(token: &str) -> String {
    format!("{:x}", Sha256::digest(token.as_bytes()))
}

impl Account {
    pub(crate) fn create_task(
        &self,
        id: &str,
        title: &str,
        session: Option<String>,
    ) -> io::Result<()> {
        let goal = Goal::new(id, 1, self.owner(), title)?;
        self.store.update(|state| {
            self.check_owner(state)?;
            match state.tasks.get(id) {
                Some(task)
                    if task.goal == goal
                        && session
                            .as_ref()
                            .is_none_or(|session| task.sessions.contains(session)) =>
                {
                    Ok(())
                }
                Some(_) => Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "Task ID already exists.",
                )),
                None => {
                    state.tasks.insert(
                        id.to_owned(),
                        Task {
                            goal,
                            sessions: session.into_iter().collect(),
                        },
                    );
                    Ok(())
                }
            }
        })
    }

    pub(crate) fn link_task(&self, id: &str, link: TaskLink) -> io::Result<()> {
        self.store.update(|state| {
            self.check_owner(state)?;
            let task = state.tasks.get_mut(id).ok_or_else(missing_task)?;
            match link {
                TaskLink::Session(session) => {
                    task.sessions.insert(session);
                }
                TaskLink::FollowUp(link) => {
                    let work = state
                        .work
                        .get_mut(&link)
                        .ok_or_else(|| invalid("Follow-up not found."))?;
                    if work.task.as_deref().is_some_and(|other| other != id) {
                        return Err(invalid("This follow-up is already linked to another task."));
                    }
                    work.task = Some(id.to_owned());
                    task.sessions.extend(work.session.iter().cloned());
                }
            }
            Ok(())
        })
    }

    pub(crate) fn issue_task_device(
        &self,
        id: &str,
        label: &str,
        now: u64,
    ) -> io::Result<(String, u64)> {
        let token = crate::identity::random_token()?;
        let expires_at = now.saturating_add(24 * 60 * 60);
        self.store.update(|state| {
            self.check_owner(state)?;
            if !state.tasks.contains_key(id) {
                return Err(missing_task());
            }
            state
                .task_devices
                .retain(|_, grant| grant.expires_at > now && grant.label != label);
            state.task_devices.insert(
                digest(&token),
                TaskDevice {
                    task: id.into(),
                    label: label.into(),
                    expires_at,
                },
            );
            Ok(())
        })?;
        Ok((token, expires_at))
    }

    pub(crate) fn revoke_task_device(&self, label: &str) -> io::Result<()> {
        self.store.update(|state| {
            self.check_owner(state)?;
            state.task_devices.retain(|_, grant| grant.label != label);
            Ok(())
        })
    }

    // Read the grant and its task projection under the same account lock as revocation.
    pub(crate) fn inspect_device_task<T>(
        &self,
        id: &str,
        token: &str,
        now: u64,
        read: impl FnOnce(&Overview, &Task) -> io::Result<T>,
    ) -> io::Result<T> {
        if token.len() != 48 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(denied());
        }
        self.store.inspect(|state| {
            self.check_owner(state)?;
            let grant = state.task_devices.get(&digest(token)).ok_or_else(denied)?;
            if grant.task != id || grant.expires_at <= now {
                return Err(denied());
            }
            read(state, state.tasks.get(id).ok_or_else(missing_task)?)
        })
    }
}

pub(crate) fn missing_task() -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, "Task not found.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_grants_are_persistent_scoped_expiring_and_rotatable() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("account.db");
        let account = Account::open(&path, "owner").unwrap();
        account.create_task("a", "A", None).unwrap();
        account.create_task("b", "B", None).unwrap();
        let (first, until) = account.issue_task_device("a", "phone", 1).unwrap();
        let persisted = String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned();
        assert!(!persisted.contains(&first));
        let account = Account::open(&path, "owner").unwrap();
        let read = |id, token, time| {
            account.inspect_device_task(id, token, time, |_, task| Ok(task.goal.text.clone()))
        };
        assert_eq!(read("a", &first, until - 1).unwrap(), "A");
        assert_eq!(
            read("b", &first, 2).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(
            read("a", &first, until).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        let (second, _) = account.issue_task_device("a", "phone", 2).unwrap();
        assert!(read("a", &first, 2).is_err());
        assert_eq!(read("a", &second, 2).unwrap(), "A");
        account.revoke_task_device("phone").unwrap();
        assert!(read("a", &second, 2).is_err());
    }
}
