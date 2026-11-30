//! `jeeves connector` — the human's own path to a connector.
//!
//! The tool (`feishu_send`) is how the **model** acts; this is how a person acts. Both go
//! through the same allowlist and the same wire code, so "it works from the terminal"
//! and "it works from a turn" cannot drift apart. The approval card is skipped here for
//! the obvious reason: the person typing the command **is** the approval.
//!
//!   jeeves connector list
//!   jeeves connector <id> login      (connectors that support browser sign-in)
//!   jeeves connector feishu --to ou_xxx --text text [--dry-run]

use std::path::Path;

use anyhow::{Result, bail};
use jeeves_connector::{authorizer, config, feishu, feishu_oauth};

pub async fn run(home: &Path, args: &[String]) -> Result<()> {
    match args.first().map(String::as_str) {
        Some("list") | None => list(home),
        Some(id) if args.get(1).is_some_and(|a| a == "login") => login(home, id).await,
        Some("feishu") => match args.get(1).map(String::as_str) {
            Some("logout") => feishu_logout(home),
            Some("status") => feishu_status(home),
            _ => feishu_send(home, &args[1..]).await,
        },
        Some("calendar") if args.get(1).is_some_and(|a| a == "test") => calendar_test(home).await,
        Some(other) => bail!(
            "Unknown connector command: {other} (try connector list, connector calendar test, or connector feishu)"
        ),
    }
}

fn list(home: &Path) -> Result<()> {
    let config = config::load(home)?;
    if let Some(feishu) = &config.feishu {
        println!(
            "feishu — app {}, receive_id_type={}",
            feishu.app_id, feishu.receive_id_type
        );
        println!(
            "  mode: {}",
            if feishu.live {
                "live (the model asks on every send; sending straight from the terminal does not ask)"
            } else {
                "draft (writes to outbox only)"
            }
        );
        if feishu.allow_recipients.is_empty() {
            println!("  allowlist: empty — nobody can be written to");
        } else {
            println!("  allowlist: {}", feishu.allow_recipients.join(", "));
        }
    }
    if config.calendar.is_some() {
        println!("calendar — configured, read-only");
    }
    if let Some(email) = &config.email {
        println!(
            "email — configured, {}",
            if email.live {
                "live requires approval"
            } else {
                "draft-only sends"
            }
        );
    }
    if config.feishu.is_none() && config.calendar.is_none() && config.email.is_none() {
        println!(
            "No connectors yet. Write {} to enable feishu (an empty allowlist means nobody can be written to).",
            home.join("connectors.json").display()
        );
        return Ok(());
    }
    Ok(())
}

/// No model, task state, or event contents in the output: verify the configured service.
async fn calendar_test(home: &Path) -> Result<()> {
    let calendar = config::load(home)?
        .calendar
        .ok_or_else(|| anyhow::anyhow!("No calendar connector configured"))?;
    let start = chrono::Utc::now();
    let end = start + chrono::Duration::days(7);
    let events =
        jeeves_connector::calendar::read_events(home, &calendar, start, end, &calendar.timezone)
            .await?;
    println!(
        "Calendar connection verified (read-only); {} events in the next seven days. No event details displayed.",
        events.len()
    );
    Ok(())
}

/// `jeeves connector <id> login` — browser authorization for any connector that registers an
/// `Authorizer`. Credentials land under `<home>/connector-auth/`.
async fn login(home: &Path, id: &str) -> Result<()> {
    let Some(authorizer) = authorizer::authorizer(id) else {
        bail!("Connector {id} does not support browser sign-in");
    };
    let sign_in = authorizer.prepare(home).map_err(anyhow::Error::msg)?;
    let ready = |url: &str| {
        eprintln!(
            "(jeeves) finish the authorisation in the browser. If it does not open, paste this address:\n{url}"
        );
        open_browser(url);
    };
    if !sign_in.run(home, &ready).await {
        bail!("Authorization did not complete; check the configuration and try again");
    }
    println!(
        "Authorization completed; credentials are stored under {}.",
        home.join("connector-auth").display()
    );
    Ok(())
}

fn open_browser(url: &str) {
    let program = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(target_os = "windows") {
        "explorer"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(program).arg(url).spawn();
}

fn feishu_logout(home: &Path) -> Result<()> {
    if feishu_oauth::logout(home)? {
        println!("Deleted the Feishu user token. To send as the user again, sign in again.");
    } else {
        println!("There was no session to begin with.");
    }
    Ok(())
}

fn feishu_status(home: &Path) -> Result<()> {
    let config = config::load(home)?;
    let identity = config
        .feishu
        .as_ref()
        .and_then(|feishu| feishu.identity().ok())
        .unwrap_or("app");
    println!("Sending identity: {identity}");
    match feishu_oauth::status(home) {
        None => println!("User token: none (sign in before sending as the user)"),
        Some((expired, expires_at)) => println!(
            "User token: {} (until {})",
            if expired {
                "expired; the next send will try to refresh it"
            } else {
                "valid"
            },
            feishu_oauth::expiry_text(expires_at)
        ),
    }
    Ok(())
}

async fn feishu_send(home: &Path, args: &[String]) -> Result<()> {
    let mut to: Option<String> = None;
    let mut text: Option<String> = None;
    let mut dry_run = false;
    let mut index = 0;
    while index < args.len() {
        let value = args.get(index + 1).cloned();
        match args[index].as_str() {
            "--to" => to = value,
            "--text" => text = value,
            "--dry-run" => {
                dry_run = true;
                index += 1;
                continue;
            }
            other => bail!("Unknown argument: {other}"),
        }
        index += 2;
    }
    let (Some(to), Some(text)) = (to, text) else {
        bail!("Usage: jeeves connector feishu --to recipient-id --text body [--dry-run]");
    };

    let config = config::load(home)?;
    let Some(feishu_config) = config.feishu else {
        bail!(
            "No feishu connector configured: write {} first",
            home.join("connectors.json").display()
        );
    };
    if !feishu_config.permits(&to) {
        bail!(
            "Recipient {to} is not on the allowlist. The allowlist is allow_recipients in {} (feishu section).",
            home.join("connectors.json").display()
        );
    }

    if dry_run || !feishu_config.live {
        let path = feishu::write_draft(home, &feishu_config, &to, &text).await?;
        println!(
            "Draft: {} ({}\n  to actually send it, set live in connectors.json and drop --dry-run)",
            path.display(),
            if feishu_config.live {
                "--dry-run asked for this one"
            } else {
                "live is not on yet"
            }
        );
        return Ok(());
    }
    let message_id = feishu::send_live(&feishu_config, home, &to, &text).await?;
    println!("Sent to {to} (message_id {message_id}).");
    Ok(())
}
