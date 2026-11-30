//! Host wiring for a human-facing connector OAuth start.

use jeeves_mcp::oauth_start;
use jeeves_protocol::ConnectorOAuthStartResponse;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::oneshot;

pub async fn start_connector_oauth(
    host: &crate::server::HostConfig,
    sessions: &crate::server::SessionControls,
    id: &str,
) -> Result<ConnectorOAuthStartResponse, String> {
    let home = host.settings().home;
    let paths = crate::server::mcp_live::config_paths(&home);
    let target = oauth_start::target(&home, id, paths)?;
    let lock = sessions.session_write_lock("connector-oauth");
    let guard = lock.try_lock_owned().map_err(
        |_| "an authorization is already in progress; complete or wait for it to expire",
    )?;
    let (tx, rx) = oneshot::channel::<Result<String, String>>();
    let pending = Arc::new(Mutex::new(Some(tx)));
    let callback = pending.clone();
    let cards = host.capabilities.clone();
    let mcp = host.mcp.clone();
    let task = tokio::spawn(async move {
        let _guard = guard;
        let refresh_mcp = target.refreshes_mcp();
        let ready = |url: &str| {
            if let Some(tx) = callback.lock().expect("OAuth ready slot lock").take() {
                let _ = tx.send(if oauth_start::https_url(url) {
                    Ok(url.to_string())
                } else {
                    Err("provider did not return a safe HTTPS authorization URL".into())
                });
            }
        };
        let result = target.sign_in(&home, &ready).await;
        if let Some(tx) = pending.lock().expect("OAuth ready slot lock").take() {
            let _ = tx.send(Err(
                "could not prepare authorization; check configuration and callback port".into(),
            ));
        }
        if result {
            if refresh_mcp {
                mcp.invalidate();
                if let Some((added, removed)) = mcp.refresh(&home).await {
                    eprintln!(
                        "(jeeves) OAuth connection refreshed: added [{}], removed [{}]",
                        added.join(", "),
                        removed.join(", ")
                    );
                }
            }
            cards.invalidate();
            eprintln!(
                "(jeeves) connector authorization completed; credentials stored, no values returned"
            );
        } else {
            eprintln!(
                "(jeeves) connector authorization failed or expired; review the service and try again"
            );
        }
    });
    match tokio::time::timeout(Duration::from_secs(20), rx).await {
        Ok(Ok(Ok(authorization_url))) => Ok(ConnectorOAuthStartResponse { authorization_url }),
        Ok(Ok(Err(error))) => {
            task.abort();
            Err(error)
        }
        _ => {
            task.abort();
            Err("authorization preparation timed out".into())
        }
    }
}
