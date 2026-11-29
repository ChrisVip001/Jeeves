//! Standalone command host. The local OS account owns the Engine home and its human review interface.
mod file_inbox;
#[cfg(feature = "react")]
mod general;
pub use file_inbox::FileInbox;
#[cfg(feature = "react")]
mod react;
#[cfg(feature = "react")]
pub mod sdk;
mod store;

use anyhow::{Context, Result, bail, ensure};
use jeeves_engine::workflow::{
    Action, Assignment, Driver, MAX_DOCUMENT_BYTES, Phase, Run, Strategy, digest,
};
#[cfg(feature = "react")]
pub use react::React;
use serde_json::json;
use std::{
    fs::{self, File},
    io::Read,
    path::Path,
};
pub use store::LocalInbox;
use store::Runs;

const USAGE: &str = "start ID copy SOURCE DEST | drive ID | status ID | approve ID REV DIGEST | deny ID REV DIGEST | read ID";
#[cfg(feature = "react")]
const MODEL_USAGE: &str = " | start ID react SOURCE DEST PROFILE GOAL | retry-model ID REV | general start|drive|status|reconcile ...";
#[cfg(not(feature = "react"))]
const MODEL_USAGE: &str = "";

pub async fn command(home: &Path, args: &[String]) -> Result<()> {
    #[cfg(feature = "react")]
    if let Some((cmd, rest)) = args.split_first()
        && cmd == "general"
    {
        return general::command(home, rest).await;
    }
    #[cfg(not(feature = "react"))]
    if matches!(
        args.first().map(String::as_str),
        Some("general" | "retry-model")
    ) || matches!(args, [cmd, _, strategy, ..] if cmd == "start" && strategy == "react")
    {
        bail!("This command requires the react feature");
    }
    let [cmd, id, rest @ ..] = args else {
        bail!("{USAGE}{MODEL_USAGE}");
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
            bail!("{USAGE}{MODEL_USAGE}");
        };
        let strategy = match (mode.as_str(), options) {
            ("copy", []) => Strategy::Copy,
            #[cfg(feature = "react")]
            ("react", [profile, goal]) => Strategy::React {
                profile: profile.clone(),
                route: React::open(home, profile)?.route,
                goal: goal.clone(),
            },
            _ => bail!("{USAGE}{MODEL_USAGE}"),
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
    #[cfg(not(feature = "react"))]
    if !matches!(run.assignment.strategy, Strategy::Copy)
        && matches!(cmd.as_str(), "drive" | "approve")
    {
        bail!("This run requires the react feature");
    }
    match (cmd.as_str(), rest) {
        ("start", _) | ("status", []) => {}
        ("drive", []) => {
            let inbox = LocalInbox::open(&dir, false).await?;
            ensure!(
                inbox.id == run.assignment.inbox,
                "different receiver identity"
            );
            #[cfg(feature = "react")]
            let model;
            let driver = match (&run.phase, &run.assignment.strategy) {
                (Phase::Ready, Strategy::Copy) => Some(Driver::Deterministic(copy_document)),
                #[cfg(feature = "react")]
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
        #[cfg(feature = "react")]
        ("retry-model", [revision]) => run.retry_model(&runs, revision.parse()?).await?,
        ("read", []) => {
            let Phase::Delivered(receipt) = &run.phase else {
                bail!("no confirmed delivery");
            };
            let inbox = LocalInbox::open(&dir, false).await?;
            print!("{}", inbox.read_delivered(run.prepared()?, receipt).await?);
            return Ok(());
        }
        _ => bail!("{USAGE}{MODEL_USAGE}"),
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
