//! Standalone channel gateway connected to a private Runtime.
use anyhow::{Context, Result, bail};
use jeeves_channels::{lark::LarkOptions, launchers, telegram::TelegramOptions};
use std::{env, path::PathBuf, sync::Arc};

fn list(name: &str) -> Vec<String> {
    env::var(name)
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

#[tokio::main]
async fn main() -> Result<()> {
    let mut args = env::args().skip(1);
    let channel = args.next().context("Expected lark or telegram")?;
    let url = args
        .next()
        .context("Expected the authorized private Runtime URL")?;
    anyhow::ensure!(args.next().is_none(), "Unexpected gateway argument");
    let runtime = launchers::connect_runtime(
        Some(url),
        env::var("JEEVES_OPS_TOKEN").ok(),
        None,
        None,
        vec![],
    )
    .await?;
    let (stop, rx) = tokio::sync::watch::channel(false);
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            let _ = stop.send(true);
        }
    });
    match channel.as_str() {
        "lark" => {
            let home = PathBuf::from(
                env::var_os("JEEVES_HOME").context("Set JEEVES_HOME for this account")?,
            );
            let options = LarkOptions {
                app_id: env::var("LARK_APP_ID")?,
                app_secret: env::var("LARK_APP_SECRET")?,
                allow: list("LARK_ALLOW"),
                claim: false,
                dispatchers: list("LARK_DISPATCHERS"),
                lark_domain: env::var("LARK_DOMAIN").is_ok_and(|d| d == "lark"),
            };
            launchers::run_lark(
                options,
                home,
                runtime,
                rx,
                Arc::new(|line| eprintln!("{line}")),
            )
            .await
        }
        "telegram" => {
            launchers::run_telegram(
                TelegramOptions::new(
                    env::var("TELEGRAM_BOT_TOKEN")?,
                    list("TELEGRAM_ALLOW"),
                    false,
                ),
                runtime,
                rx,
            )
            .await
        }
        _ => bail!("Unknown channel {channel}"),
    }
}
