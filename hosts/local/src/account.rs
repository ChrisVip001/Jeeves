use agent_kernel::Model;
use agent_personal::{AskError, Personal};
use agent_protocol::{ContextSelection, Goal, PersonalCommand as Cmd};
use std::{io, path::Path};

/// One local OS user owns the private directory. Never accept identity from CLI arguments.
pub const LOCAL_OWNER: &str = "local-owner";

fn open(path: &Path, create: bool) -> io::Result<Personal> {
    if path.try_exists()? == create {
        return Err(if create {
            io::ErrorKind::AlreadyExists
        } else {
            io::ErrorKind::NotFound
        }
        .into());
    }
    Personal::open(path, LOCAL_OWNER)
}

pub fn account(path: &Path, command: Cmd<'_>) -> io::Result<serde_json::Value> {
    let owner = open(path, matches!(command, Cmd::Init))?;
    match command {
        Cmd::Query | Cmd::Init => {}
        Cmd::Next => return Ok(serde_json::to_value(owner.next_wake()?)?),
        Cmd::Tick(now) => owner.tick(now)?,
        Cmd::Revoke(id, now) => owner.revoke(id, now)?,
        Cmd::Remind {
            id,
            text,
            source,
            due,
            now,
        } => owner.remind(id, text, source, due, now)?,
        Cmd::Reschedule {
            id,
            revision,
            due,
            now,
        } => owner.reschedule(id, revision, due, now)?,
        Cmd::Preference {
            key,
            revision,
            value,
            now,
        } => owner.preference(key, revision, value, now)?,
    }
    Ok(serde_json::to_value(owner.view()?)?)
}

pub async fn advice<M: Model>(
    path: &Path,
    model: M,
    text: &str,
    context: ContextSelection<'_>,
    approve: impl FnOnce(&str) -> io::Result<bool>,
) -> io::Result<String> {
    let goal = Goal::new("conversation", 1, LOCAL_OWNER, text)?;
    open(path, false)?
        .ask(model, &goal, context, approve)
        .await
        .map_err(|err| match err {
            AskError::Context(error) => error,
            AskError::Run(_) => io::Error::other("model request failed"),
        })?
        .answer
        .ok_or_else(|| io::Error::other("missing answer"))
}
