//! Standalone command host. The local OS account owns the Engine home and its human review interface.
mod file_inbox;
mod general;
pub use file_inbox::FileInbox;
mod react;
mod store;

use anyhow::{Context, Result, bail, ensure};
use jeeves_engine::workflow::{
    Action, Assignment, Driver, MAX_DOCUMENT_BYTES, Phase, Run, Strategy, digest,
};
pub use react::React;
use serde_json::json;
use std::{
    fs::{self, File},
    io::Read,
    path::Path,
};
pub use store::LocalInbox;
use store::Runs;

const USAGE: &str = "start ID copy SOURCE DEST | start ID react SOURCE DEST PROFILE GOAL | drive ID | status ID | approve ID REV DIGEST | deny ID REV DIGEST | retry-model ID REV | read ID | general start|drive|status|reconcile ...";

pub async fn command(home: &Path, args: &[String]) -> Result<()> {
    if let Some((cmd, rest)) = args.split_first()
        && cmd == "general"
    {
        return general::command(home, rest).await;
    }
    let [cmd, id, rest @ ..] = args else {
        bail!("{USAGE}");
    };
    let dir = home.join("engine");
    let start = cmd == "start";
    if start {
        prepare_directory(&dir)?;
    }
    let runs = Runs::open(&dir, start).await?;
    let _owner = if matches!(
        cmd.as_str(),
        "start" | "drive" | "approve" | "deny" | "retry-model"
    ) {
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join(digest(&["owner", id])))?;
        file.try_lock().context("another command owns this run")?;
        Some(file)
    } else {
        None
    };
    let mut run = if start {
        let [mode, source, destination, options @ ..] = rest else {
            bail!("{USAGE}");
        };
        let strategy = match (mode.as_str(), options) {
            ("copy", []) => Strategy::Copy,
            ("react", [profile, goal]) => Strategy::React {
                profile: profile.clone(),
                route: React::open(home, profile)?.route,
                goal: goal.clone(),
            },
            _ => bail!("{USAGE}"),
        };
        let mut snapshot = String::new();
        File::open(source)?
            .take(MAX_DOCUMENT_BYTES as u64 + 1)
            .read_to_string(&mut snapshot)?;
        let inbox = LocalInbox::open(&dir, true).await?;
        runs.admit(Assignment {
            id: id.clone(),
            strategy,
            source: snapshot,
            inbox: inbox.id,
            destination: destination.clone(),
        })
        .await?
    } else {
        runs.load(id).await?
    };
    match (cmd.as_str(), rest) {
        ("start", _) | ("status", []) => {}
        ("drive", []) => {
            let inbox = LocalInbox::open(&dir, false).await?;
            ensure!(
                inbox.id == run.assignment.inbox,
                "different receiver identity"
            );
            let model;
            let driver = match (&run.phase, &run.assignment.strategy) {
                (Phase::Ready, Strategy::Copy) => Some(Driver::Deterministic(copy_document)),
                (Phase::Ready, Strategy::React { profile, .. }) => {
                    model = React::open(home, profile)?;
                    Some(Driver::ReAct {
                        model: &model,
                        route: &model.route,
                    })
                }
                _ => None,
            };
            run.drive(&runs, &inbox, driver, now).await?;
        }
        ("approve" | "deny", [revision, token]) => {
            let validity = if cmd == "approve" {
                let mut settings = jeeves_config::Settings::from_env();
                jeeves_config::apply_patch(&jeeves_config::read_patch(home)?, &mut settings);
                u64::try_from(settings.approval_timeout_secs)
                    .context("negative approval timeout")?
            } else {
                0
            };
            run.review(
                &runs,
                revision.parse()?,
                token,
                cmd == "approve",
                now()?,
                validity,
            )
            .await?
        }
        ("retry-model", [revision]) => run.retry_model(&runs, revision.parse()?).await?,
        ("read", []) => {
            let Phase::Delivered(receipt) = &run.phase else {
                bail!("no confirmed delivery");
            };
            let inbox = LocalInbox::open(&dir, false).await?;
            print!("{}", inbox.read_delivered(run.prepared()?, receipt).await?);
            return Ok(());
        }
        _ => bail!("{USAGE}"),
    }
    print_status(&run)
}

fn now() -> Result<u64> {
    Ok(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs())
}

pub fn copy_document(run: &Run) -> Action {
    if run.observed_source {
        Action::Deliver(run.assignment.source.clone())
    } else {
        Action::ReadSource { continuation: None }
    }
}

fn print_status(run: &Run) -> Result<()> {
    let op = run.operation.as_ref();
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "run": run.assignment.id, "executionId": run.execution_id, "revision": run.revision, "phase": run.phase,
            "strategy": run.assignment.strategy, "observedSource": run.observed_source, "modelAttempts": run.attempts,
            "reviews": run.reviews, "operation": op, "approvalDigest": op.map(|op| op.digest()),
        }))?
    );
    Ok(())
}

pub fn prepare_directory(dir: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.recursive(true).create(dir)?;
    Ok(())
}
