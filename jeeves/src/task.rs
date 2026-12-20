//! A task groups related product records under one owner goal.
use crate::commitments::{Overview, tasks::missing_task};
use crate::identity::validate_id;
use crate::workbench::{GeneralHost, SessionMeta, invalid, now_ms};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
};

pub use jeeves_runtime::Goal;

#[derive(Serialize, Deserialize)]
pub struct Task {
    pub goal: Goal,
    pub sessions: BTreeSet<String>,
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    content = "id",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub(crate) enum TaskLink {
    Session(String),
    FollowUp(String),
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Create {
        id: String,
        title: String,
        session: Option<String>,
    },
    Link {
        id: String,
        link: TaskLink,
    },
}

impl GeneralHost {
    pub fn task_request(&self, body: Value) -> io::Result<Value> {
        let request = serde_json::from_value(body).map_err(|error| invalid(error.to_string()))?;
        // Serialize session lookup with deletion and relocation.
        let _lock = self.ownership_lock().map_err(io::Error::other)?;
        let account = self.owner_account()?;
        let id = match request {
            Request::Create { id, title, session } => {
                validate_id(&id)?;
                let title = title.trim();
                if title.is_empty() || title.len() > 2000 || title.chars().any(char::is_control) {
                    return Err(invalid("Enter a task title up to 2,000 bytes."));
                }
                if let Some(session) = &session {
                    self.require_task_session(session)?;
                }
                account.create_task(&id, title, session)?;
                id
            }
            Request::Link { id, link } => {
                validate_id(&id)?;
                match &link {
                    TaskLink::Session(session) => self.require_task_session(session)?,
                    TaskLink::FollowUp(follow_up) => validate_id(follow_up)?,
                }
                account.link_task(&id, link)?;
                id
            }
        };
        self.task_view(Some(&id))
    }

    fn require_task_session(&self, id: &str) -> io::Result<()> {
        validate_id(id)?;
        if self.session_meta(id)?.is_none() {
            return Err(invalid("Conversation no longer available."));
        }
        Ok(())
    }

    pub fn task_view(&self, id: Option<&str>) -> io::Result<Value> {
        let state = if self.have_work()? {
            self.owner_account()?.view()?
        } else {
            Overview::default()
        };
        let task = id
            .map(|id| state.tasks.get(id).ok_or_else(missing_task))
            .transpose()?;
        if state.tasks.is_empty() {
            return Ok(json!({"tasks": []}));
        }
        let sessions = self
            .session_index()?
            .into_iter()
            .map(|meta| (meta.id.clone(), meta))
            .collect::<BTreeMap<_, _>>();
        let mut follow_ups: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (id, work) in &state.work {
            if let Some(task) = work.task.as_deref() {
                follow_ups.entry(task).or_default().push(id);
            }
        }
        let view = |task: &Task| {
            owner_task_view(
                task,
                &sessions,
                follow_ups
                    .get(task.goal.id.as_str())
                    .map_or(&[], |ids| ids.as_slice()),
            )
        };
        match task {
            Some(task) => Ok(view(task)),
            None => Ok(json!({"tasks": state.tasks.values().map(view).collect::<Vec<_>>()})),
        }
    }

    pub fn issue_task_device(&self, id: &str, label: &str) -> io::Result<Value> {
        validate_id(id)?;
        validate_id(label)?;
        let (token, expires_at) =
            self.owner_account()?
                .issue_task_device(id, label, now_ms() / 1000)?;
        Ok(json!({"task": id, "device": label, "token": token, "expires_at": expires_at}))
    }

    pub fn revoke_task_device(&self, label: &str) -> io::Result<()> {
        validate_id(label)?;
        self.owner_account()?.revoke_task_device(label)
    }

    pub(crate) fn device_task_view(&self, id: &str, token: &str) -> io::Result<Value> {
        if !self.have_work()? {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.owner_account()?
            .inspect_device_task(id, token, now_ms() / 1000, |state, task| {
                let mut follow_ups = Vec::new();
                for (id, work) in &state.work {
                    if work.task.as_deref() != Some(task.goal.id.as_str()) {
                        continue;
                    }
                    let item = state
                        .commitments
                        .get(id)
                        .ok_or_else(|| io::Error::other("Missing commitment."))?;
                    let handoff = work.simulation.as_ref().map(|plan| {
                        let status = self
                            .handoff_report(plan)
                            .ok()
                            .map_or_else(|| json!("unknown"), |report| json!(report.status));
                        json!({"operation": plan.operation, "status": status})
                    });
                    follow_ups.push(json!({
                        "id": id, "status": item.status, "next_check": item.next_check,
                        "finding": work.checks.last().map(|check| check.finding),
                        "outcome": work.result.as_ref().map(|result| result.outcome),
                        "handoff": handoff,
                    }));
                }
                Ok(json!({
                    "id": task.goal.id, "title": task.goal.text, "revision": task.goal.revision,
                    "follow_ups": follow_ups,
                }))
            })
    }
}

fn owner_task_view(
    task: &Task,
    sessions: &BTreeMap<String, SessionMeta>,
    follow_ups: &[&str],
) -> Value {
    let sessions = task
        .sessions
        .iter()
        .map(|id| match sessions.get(id) {
            Some(meta) => {
                json!({"id": id, "title": meta.title, "workspace": meta.cwd, "available": true})
            }
            None => json!({"id": id, "available": false}),
        })
        .collect::<Vec<_>>();
    json!({"goal": task.goal, "sessions": sessions, "follow_ups": follow_ups})
}
