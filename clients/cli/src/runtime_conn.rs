//! The CLI's connection to the resident Runtime: `<home>/runtime.sock`, served by
//! `jeeves runtime`. The REPL and the `memory` / `schedule` maintenance commands are clients of
//! that one process; none of them opens state.db or starts a runtime of its own.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Result, bail};
use jeeves_client::{RuntimeClient, StdioRuntimeClient};
use serde::Serialize;
use serde::de::DeserializeOwned;

/// One connection to the Runtime serving `home`.
pub struct Runtime {
    pub client: Arc<StdioRuntimeClient>,
    pub home: PathBuf,
}

impl Runtime {
    /// Connects, or explains how to start the Runtime when nothing is listening.
    pub async fn connect(home: &Path) -> Result<Self> {
        let path = jeeves_ops::local_socket::socket_path(home);
        match StdioRuntimeClient::connect_socket(&path).await {
            Ok(client) => Ok(Self {
                client,
                home: home.to_path_buf(),
            }),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                ) =>
            {
                bail!(
                    "No Jeeves Runtime is running for {}.\nStart it with `jeeves runtime` (or keep it running with `jeeves service install --start`), then try again.",
                    home.display()
                )
            }
            Err(error) => bail!("Could not reach the Runtime at {}: {error}", path.display()),
        }
    }

    /// One request; the error is the Runtime's own message.
    pub async fn call<T: DeserializeOwned>(
        &self,
        method: &str,
        params: impl Serialize,
    ) -> Result<T, String> {
        let params = serde_json::to_value(params).map_err(|e| e.to_string())?;
        let value = self
            .client
            .request(method, params)
            .await
            .map_err(|e| e.message)?;
        serde_json::from_value(value).map_err(|e| format!("unexpected {method} reply: {e}"))
    }

    /// Ends this connection; the Runtime keeps serving its other clients.
    pub async fn close(&self) -> Result<()> {
        self.client.shutdown().await
    }
}
