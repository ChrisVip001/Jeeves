//! Follow-ups are explicit owner actions, independent of the model transcript.
//! A wake may read only the selected regular file. Never invoke a project hook.
use crate::commitments::{
    Kind, Overview, Policy, Skill, Trigger,
    work::{Change, Options, Source},
};
use crate::identity::{Principal, validate_id};
use crate::workbench::{GeneralHost, invalid, now_ms};
use jeeves_runtime::Goal;
use rustix::fs::{Mode, OFlags, openat};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Read},
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};

mod response;
#[cfg(test)]
mod tests;

const LIMIT: u64 = 16 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    List,
    Policy {
        revision: u64,
        policy: Policy,
    },
    Preference {
        key: String,
        revision: u64,
        value: Option<String>,
    },
    Publish {
        name: String,
        skill: Skill,
    },
    Artifact {
        id: String,
    },
    Inspect {
        session: String,
        path: String,
    },
    Create {
        id: String,
        title: String,
        session: Option<String>,
        path: Option<String>,
        version: Option<String>,
        due_at: i64,
        #[serde(default)]
        options: Box<Options>,
    },
    Change {
        id: String,
        revision: u64,
        change: Change,
    },
}

pub(crate) fn minute() -> i64 {
    (now_ms() / 60_000) as i64
}

fn valid_due(at: i64, now: i64) -> io::Result<()> {
    if !(now..=now + 10 * 366 * 1440).contains(&at) {
        return Err(invalid("Choose a time within the next ten years."));
    }
    Ok(())
}

// Traversing open directories also protects a check against a parent becoming
// a symlink between validation and reading. Bind the original workspace inode.
fn read_selected(
    root: &Path,
    relative: &Path,
    expected: Option<&str>,
) -> io::Result<(String, Vec<u8>)> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let mut dir = File::open("/")?;
    for component in root.components() {
        match component {
            Component::RootDir => continue,
            Component::Normal(name) => {
                dir = openat(&dir, name, flags | OFlags::DIRECTORY, Mode::empty())?.into()
            }
            _ => return Err(invalid("Invalid working folder.")),
        }
    }
    let meta = dir.metadata()?;
    let identity = format!("{}:{}", meta.dev(), meta.ino());
    if expected.is_some_and(|scope| scope != identity) {
        return Err(invalid("Working folder changed. Review the file again."));
    }
    let mut components = relative.components().peekable();
    while let Some(component) = components.next() {
        let Component::Normal(name) = component else {
            return Err(invalid("Choose a file inside this working folder."));
        };
        if name.eq_ignore_ascii_case(".git") || name.eq_ignore_ascii_case(".jeeves") {
            return Err(invalid("Private state cannot be watched."));
        }
        if components.peek().is_some() {
            dir = openat(&dir, name, flags | OFlags::DIRECTORY, Mode::empty())?.into();
            continue;
        }
        let file = File::from(openat(&dir, name, flags, Mode::empty())?);
        let meta = file.metadata()?;
        if !meta.is_file() || meta.nlink() != 1 || meta.len() > LIMIT {
            return Err(invalid(
                "Select one regular file up to 16 MiB, without links.",
            ));
        }
        let mut bytes = Vec::new();
        (&file).take(LIMIT + 1).read_to_end(&mut bytes)?;
        let after = file.metadata()?;
        if bytes.len() as u64 != meta.len()
            || after.len() != meta.len()
            || after.nlink() != 1
            || after.modified()? != meta.modified()?
            || after.ctime() != meta.ctime()
            || after.ctime_nsec() != meta.ctime_nsec()
        {
            return Err(invalid("File changed while reading. Try again."));
        }
        return Ok((identity, bytes));
    }
    Err(invalid("Select a file."))
}

impl GeneralHost {
    pub(crate) fn check_active_work(&self, session: &str) -> Result<(), String> {
        if !self.have_work().map_err(|e| e.to_string())? {
            return Ok(());
        }
        let state = self
            .owner_account()
            .and_then(|p| p.view())
            .map_err(|e| e.to_string())?;
        let names = state
            .work
            .iter()
            .filter(|(id, w)| {
                w.session.as_deref() == Some(session)
                    && state.commitments.get(*id).is_none_or(|item| w.active(item))
            })
            .map(|(_, w)| w.goal.text.as_str())
            .collect::<Vec<_>>();
        if !names.is_empty() {
            return Err(format!(
                "Cancel linked follow-ups first: {}",
                names.join(", ")
            ));
        }
        Ok(())
    }

    fn workspace_for_work(&self, session: &str) -> io::Result<PathBuf> {
        validate_id(session)?;
        let meta = self
            .session_meta(session)?
            .filter(|m| m.id == session)
            .ok_or_else(|| invalid("Conversation no longer available."))?;
        let cwd = PathBuf::from(meta.cwd);
        if !cwd.is_absolute() || cwd.parent().is_none() || cwd.canonicalize()? != cwd {
            return Err(invalid("Working folder no longer available."));
        }
        Ok(cwd)
    }

    pub(crate) fn selected(
        &self,
        session: &str,
        raw: &str,
        expected: Option<&str>,
    ) -> io::Result<Source> {
        self.selection(session, raw, expected).map(|(s, _)| s)
    }

    fn selection(
        &self,
        session: &str,
        raw: &str,
        expected: Option<&str>,
    ) -> io::Result<(Source, Vec<u8>)> {
        if raw.is_empty() || raw.len() > 4096 || raw.chars().any(char::is_control) {
            return Err(invalid("Invalid file path."));
        }
        let root = self.workspace_for_work(session)?;
        let path = Path::new(raw);
        let relative = path.strip_prefix(&root).unwrap_or(path);
        let private = self.home().canonicalize()?;
        if root.join(relative).starts_with(&private)
            && root.parent() != Some(&private.join("general/workspaces"))
        {
            return Err(invalid("Private state cannot be watched."));
        }
        let (workspace, bytes) = read_selected(&root, relative, expected)?;
        Ok((
            Source {
                workspace,
                path: relative.to_string_lossy().into_owned(),
                baseline: format!("{:x}", Sha256::digest(&bytes)),
            },
            bytes,
        ))
    }

    /// Never take a timestamp, identity or workspace root from the client.
    pub fn follow_request(&self, mut body: Value) -> io::Result<Value> {
        if let Some(object) = body.as_object_mut()
            && object
                .get("action")
                .is_some_and(|action| action == "simulate")
        {
            object.remove("action");
            self.simulate_handoff(body)?;
            return self.follow_view(minute());
        }
        self.follow_at(
            serde_json::from_value(body).map_err(|e| invalid(e.to_string()))?,
            minute(),
        )
    }

    fn follow_at(&self, request: Request, now: i64) -> io::Result<Value> {
        match request {
            Request::Inspect { session, path } => {
                let source = self.selected(&session, &path, None)?;
                return Ok(json!({"path":source.path, "version":source.baseline,
                    "isolation":Self::isolation_available(), "destination":self.draft_route(&session).ok().map(|(_,route)|route)}));
            }
            Request::Create {
                id,
                title,
                session,
                path,
                version,
                due_at,
                mut options,
            } => {
                if let Some(weekly) = &mut options.weekly
                    && let Some(name) = &mut weekly.name
                {
                    validate_id(name)?;
                    *name = format!("follow/{name}");
                }
                validate_id(&id)?;
                valid_due(due_at, now)?;
                if title.len() > 2000 {
                    return Err(invalid("Shorten the goal."));
                }
                // Same order as session deletion and relocation.
                let _lock = self.ownership_lock().map_err(io::Error::other)?;
                let goal = Goal::new(&id, 1, Principal::local().owner(), title.trim())?;
                let source = match (&session, path, version) {
                    (Some(s), Some(path), Some(version)) => {
                        let source = self.selected(s, &path, None)?;
                        if source.baseline != version {
                            return Err(invalid(
                                "The file changed. Review the latest version first.",
                            ));
                        }
                        Some(source)
                    }
                    (s, None, None) => {
                        if let Some(s) = s {
                            self.workspace_for_work(s)?;
                        }
                        None
                    }
                    _ => return Err(invalid("Review the selected file before scheduling.")),
                };
                if let Some(response) = &mut options.response {
                    self.validate_response(session.as_deref(), response, due_at, now)?;
                }
                self.owner_account()?
                    .follow(goal, session, source, *options, due_at, now)?;
            }
            Request::Change {
                id,
                revision,
                change,
            } => {
                if let Change::Reschedule { due_at } = change {
                    valid_due(due_at, now)?;
                }
                self.owner_account()?
                    .change_work(&id, revision, change, now)?;
            }
            Request::Policy { revision, policy } => {
                if let Some(until) = policy.vacation_until {
                    valid_due(until, now)?;
                }
                self.owner_account()?.set_policy(revision, policy, now)?;
            }
            Request::Preference {
                key: name,
                revision,
                value,
            } => {
                validate_id(&name)?;
                if value.as_ref().is_some_and(|s| s.len() > 2000) {
                    return Err(invalid("Shorten the preference."));
                }
                self.owner_account()?.preference(
                    &format!("follow/{name}"),
                    revision,
                    value.as_deref().map(|s| (s, "workbench")),
                    now,
                )?;
            }
            Request::Publish { name, skill } => {
                validate_id(&name)?;
                if skill.message.len() > 2000
                    || skill.requires.len() > 32
                    || skill.requires.iter().any(|s| s.len() > 128)
                {
                    return Err(invalid("Shorten the skill or its required permissions."));
                }
                self.owner_account()?
                    .publish(&format!("follow/{name}"), skill, now)?;
            }
            Request::Artifact { id } => return self.read_artifact(&id),
            Request::List => {}
        }
        self.follow_view(now)
    }

    fn follow_view(&self, now: i64) -> io::Result<Value> {
        let state = if self.have_work()? {
            self.owner_account()?.view()?
        } else {
            Overview::default()
        };
        // Project only workbench preferences. The account may also contain
        // unrelated private notes, reminders and grants.
        let preferences = state
            .preferences
            .iter()
            .filter_map(|(name, v)| Some((name.strip_prefix("follow/")?, v)))
            .collect::<std::collections::BTreeMap<_, _>>();
        let skills = state
            .skills
            .iter()
            .filter_map(|(name, v)| Some((name.strip_prefix("follow/")?, v)))
            .collect::<std::collections::BTreeMap<_, _>>();
        let mut items = vec![];
        for (id, work) in &state.work {
            let item = state
                .commitments
                .get(id)
                .ok_or_else(|| invalid("Missing commitment."))?;
            let weekly = match &item.trigger {
                Trigger::Weekly { approved, follow } => {
                    Some(json!({"approved":approved, "follow":follow,
                    "name":item.source.strip_prefix("follow/")}))
                }
                _ => None,
            };
            let mut view = json!({
                "id":id,"title":work.goal.text,"goal_revision":work.goal.revision,"task":work.task,
                "session":work.session,"path":work.source.as_ref().map(|s| &s.path),
                "baseline":work.source.as_ref().map(|s| &s.baseline),
                "revision":item.revision,"status":item.status,"due_at":item.due_at,
                "next_check":item.next_check,"checks":work.checks,"unread":work.unread(),
                "active":work.active(item),"weekly":weekly,
                "simulation":work.simulation,"simulation_closed":work.simulation_closed,
                "simulation_observed":work.checks.last().filter(|c|c.arrival).and_then(|c|c.observed.as_ref()),
                "options":{"on_change":work.options.on_change,"response":work.options.response},"result":work.result,
            });
            if let Some(plan) = &work.simulation
                && let Ok(report) = self.handoff_report(plan)
            {
                view["report"] = json!(report);
            }
            items.push(view);
        }
        Ok(
            json!({"enabled":true,"device_enabled":true,"now":now,"items":items,
            "policy":state.policy,"policy_revision":state.policy_revision,
            "preferences":preferences,"skills":skills,
            "conflicts":state.conflicts(),"metrics":state.metrics(now)}),
        )
    }

    /// One pass of the background worker: queue what is due, run every check,
    /// then one approved response at a time so reminders never wait for a backlog.
    /// Another live service holding the fence makes this a no-op.
    pub async fn process_events(&self) -> io::Result<usize> {
        if !self.have_work()? {
            return Ok(0);
        }
        let owner = self.owner_account()?;
        let Some(_worker) = owner.worker_fence()? else {
            return Ok(0);
        };
        let mut handled = 0;
        let mut failed = None;
        loop {
            let host = self.clone();
            match tokio::task::spawn_blocking(move || host.wake_at(minute()))
                .await
                .map_err(io::Error::other)?
            {
                Ok(count) => handled += count,
                Err(e) => failed = Some(e),
            }
            let Some(event) = owner.claim_event(Kind::Respond, minute())? else {
                break;
            };
            let result = self.respond(&owner, &event.trigger).await;
            owner.settle_event(&event, minute(), result.as_ref().err())?;
            match result {
                Ok(count) => handled += count,
                Err(e) => failed = Some(e),
            }
        }
        failed.map_or(Ok(handled), Err)
    }

    /// Timers and watched files only queue events. One failing check backs off
    /// without holding up the others.
    fn wake_at(&self, now: i64) -> io::Result<usize> {
        if !self.have_work()? {
            return Ok(0);
        }
        let owner = self.owner_account()?;
        let read = |session: &str, source: &Source| {
            Ok(self
                .selected(session, &source.path, Some(&source.workspace))?
                .baseline)
        };
        owner.enqueue_due(now)?;
        for watch in owner.watches()? {
            if owner.file_event(&watch.subject, watch.revision, now, read)? {
                owner.enqueue_check(&watch, now)?;
            }
        }
        let mut checked = 0;
        let mut failed = None;
        while let Some(event) = owner.claim_event(Kind::Check, now)? {
            let at = &event.trigger;
            let result = owner.check_work(&at.subject, at.revision, at.due_at, now, read);
            owner.settle_event(&event, now, result.as_ref().err())?;
            match result {
                Ok(done) => checked += usize::from(done),
                Err(e) => failed = Some(e),
            }
        }
        failed.map_or(Ok(checked), Err)
    }
}
