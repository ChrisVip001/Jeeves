//! Terminal argument and confirmation handling for one local account.
use agent_protocol::{ContextSelection, PersonalCommand as Cmd};
use std::fs::OpenOptions;
use std::io::{self, BufReader, Error, ErrorKind};
use std::path::Path;
fn usage() -> Error {
    Error::new(
        ErrorKind::InvalidInput,
        "agent-personal init FILE | query FILE | next FILE | tick FILE UTC_MINUTE | revoke FILE ID UTC_MINUTE\n\
         agent-personal remind FILE ID TEXT SOURCE DUE_MINUTE NOW_MINUTE | reschedule FILE ID REVISION DUE_MINUTE NOW_MINUTE\n\
         agent-personal prefer FILE KEY REVISION VALUE SOURCE NOW_MINUTE | forget FILE KEY REVISION NOW_MINUTE\n\
         agent-personal ask FILE <deepseek|gpt> MODEL QUESTION [--commitment ID REVISION] [--preference KEY REVISION]\n\
         Pipe the API key to stdin for ask. Review the exact request on the controlling terminal.",
    )
}

fn context(mut args: &[String]) -> io::Result<ContextSelection<'_>> {
    let mut selected = ContextSelection::default();
    while let [flag, key, revision, rest @ ..] = args {
        let field = match flag.as_str() {
            "--commitment" => &mut selected.commitment,
            "--preference" => &mut selected.preference,
            _ => return Err(usage()),
        };
        let revision = revision.parse().map_err(|_| usage())?;
        if field.is_some() || key.trim().is_empty() || revision == 0 {
            return Err(usage());
        }
        *field = Some((key, revision));
        args = rest;
    }
    if !args.is_empty() {
        return Err(usage());
    }
    Ok(selected)
}

async fn ask(path: &Path, args: &[String]) -> io::Result<()> {
    let [vendor, model, question, extra @ ..] = args else {
        return Err(usage());
    };
    let selected = context(extra)?;
    let provider = agent_cli::connect(vendor, model)?;
    let answer = agent_local::advice(path, provider, question, selected, |text| {
        let tty = OpenOptions::new().read(true).write(true).open("/dev/tty")?;
        let notice = format!(
            "One paid request for advice. No actions are available.\n\
             Send the following text to {vendor:?} model {model:?}?\n{text:?}"
        );
        agent_cli::confirm(&mut BufReader::new(tty), &notice)
    })
    .await?;
    println!("{}", serde_json::json!({ "advice": answer }));
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let minute = |s: &str| s.parse().map_err(|_| usage());
    let path = Path::new(args.get(1).ok_or_else(usage)?);
    let rev = |s: &str| s.parse().map_err(|_| usage());
    let cmd = match args.as_slice() {
        [cmd, _] if cmd == "init" => Cmd::Init,
        [cmd, _] if cmd == "query" => Cmd::Query,
        [cmd, _] if cmd == "next" => Cmd::Next,
        [cmd, _, args @ ..] if cmd == "ask" => return ask(path, args).await,
        [cmd, _, time] if cmd == "tick" => Cmd::Tick(minute(time)?),
        [cmd, _, id, time] if cmd == "revoke" => Cmd::Revoke(id, minute(time)?),
        [cmd, _, id, text, source, due, time] if cmd == "remind" => Cmd::Remind {
            id,
            text,
            source,
            due: minute(due)?,
            now: minute(time)?,
        },
        [cmd, _, id, version, due, time] if cmd == "reschedule" => Cmd::Reschedule {
            id,
            revision: rev(version)?,
            due: minute(due)?,
            now: minute(time)?,
        },
        [cmd, _, key, version, value, source, time] if cmd == "prefer" => Cmd::Preference {
            key,
            revision: rev(version)?,
            value: Some((value, source)),
            now: minute(time)?,
        },
        [cmd, _, key, version, time] if cmd == "forget" => Cmd::Preference {
            key,
            revision: rev(version)?,
            value: None,
            now: minute(time)?,
        },
        _ => return Err(usage()),
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&agent_local::account(path, cmd)?)?
    );
    Ok(())
}
