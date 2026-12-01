//! `<home>/runtime.sock`: the resident Runtime's door for local command-line clients.
//!
//! The terminal REPL and the `jeeves memory` / `jeeves schedule` commands connect here instead
//! of opening state.db or starting a second runtime, so every client on this machine talks to
//! the one process that holds the execution lock. The lines are the same newline-delimited
//! JSON-RPC that `jeeves app-server` speaks on stdio: requests are forwarded to the one
//! app-server child, answers go back under the caller's own id, and every notification is
//! pushed to every connection as a `turn/notification` line.
//!
//! The socket file is `0600` inside the home directory, so only the owner of this Runtime can
//! connect; that is the whole of its authentication, as with a Docker or ssh-agent socket. The
//! full method surface is available, unlike `/api/gateway/rpc`, because nobody else can reach it.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use jeeves_protocol::{
    ErrorObject, JSONRPC_VERSION, JsonRpcError, JsonRpcMessage, JsonRpcRequest, JsonRpcResponse,
    ServerNotification, codes,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{broadcast, mpsc};

use crate::AppServer;

/// The socket's file name inside the Runtime home.
pub const SOCKET_NAME: &str = "runtime.sock";

/// Where the resident Runtime for `home` listens.
pub fn socket_path(home: &Path) -> PathBuf {
    home.join(SOCKET_NAME)
}

/// Removes the socket file when the Runtime stops, so a later client gets "not running" instead
/// of connecting to a dead path.
pub(crate) struct Listening {
    path: PathBuf,
    accept: tokio::task::JoinHandle<()>,
}

impl Drop for Listening {
    fn drop(&mut self) {
        self.accept.abort();
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Binds `<home>/runtime.sock` (replacing a file left by a Runtime that did not exit cleanly)
/// and serves it until the app-server stops.
pub(crate) fn listen(app: Arc<AppServer>) -> Result<Listening> {
    let path = socket_path(app.home());
    match std::fs::remove_file(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error).with_context(|| format!("removing the stale {}", path.display()));
        }
    }
    let listener = UnixListener::bind(&path).with_context(|| {
        format!(
            "binding the local Runtime socket {} (a socket path must stay under about 100 bytes; pick a shorter JEEVES_HOME if it is longer)",
            path.display()
        )
    })?;
    restrict(&path)?;
    let accept = tokio::spawn(accept_loop(listener, app));
    Ok(Listening { path, accept })
}

fn restrict(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .with_context(|| format!("restricting {} to its owner", path.display()))
}

async fn accept_loop(listener: UnixListener, app: Arc<AppServer>) {
    let stopping = app.stopping();
    tokio::pin!(stopping);
    loop {
        tokio::select! {
            _ = &mut stopping => break,
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    tokio::spawn(serve_connection(stream, Arc::clone(&app)));
                }
                Err(error) => {
                    eprintln!("(jeeves) the local Runtime socket stopped accepting: {error}");
                    break;
                }
            },
        }
    }
}

/// One client: a writer task owns the socket's write half, a forwarder pushes every
/// notification, and each request runs as its own task so a long `turn/start` never blocks the
/// `approval/respond` that same client sends while the turn waits.
async fn serve_connection(stream: UnixStream, app: Arc<AppServer>) {
    let (reader, mut writer) = stream.into_split();
    let (lines, mut outbox) = mpsc::unbounded_channel::<String>();

    let write = tokio::spawn(async move {
        while let Some(mut line) = outbox.recv().await {
            line.push('\n');
            if writer.write_all(line.as_bytes()).await.is_err() || writer.flush().await.is_err() {
                break;
            }
        }
    });

    let mut notes = app.subscribe();
    let pushes = lines.clone();
    let forward = tokio::spawn(async move {
        loop {
            match notes.recv().await {
                Ok(note) => {
                    if pushes.send(notification_line(&note)).is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    let mut requests = BufReader::new(reader).lines();
    while let Ok(Some(line)) = requests.next_line().await {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let request = match serde_json::from_str::<JsonRpcRequest>(line) {
            Ok(request) => request,
            Err(error) => {
                let _ = lines.send(error_line(
                    None,
                    ErrorObject {
                        code: codes::PARSE_ERROR,
                        message: format!("not a JSON-RPC request: {error}"),
                        data: None,
                    },
                ));
                continue;
            }
        };
        let app = Arc::clone(&app);
        let reply = lines.clone();
        tokio::spawn(async move {
            let params = request.params.unwrap_or(serde_json::Value::Null);
            let line = match app.call(&request.method, params).await {
                Ok(result) => serde_json::to_string(&JsonRpcMessage::Response(JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.into(),
                    id: request.id,
                    result,
                }))
                .expect("a JSON value serializes"),
                Err(error) => error_line(Some(request.id), error),
            };
            let _ = reply.send(line);
        });
    }
    forward.abort();
    drop(lines);
    let _ = write.await;
}

fn error_line(id: Option<jeeves_protocol::RequestId>, error: ErrorObject) -> String {
    serde_json::to_string(&JsonRpcMessage::Error(JsonRpcError {
        jsonrpc: JSONRPC_VERSION.into(),
        id,
        error,
    }))
    .expect("an error object serializes")
}

fn notification_line(note: &ServerNotification) -> String {
    serde_json::to_string(&serde_json::json!({
        "jsonrpc": JSONRPC_VERSION,
        "method": "turn/notification",
        "params": note,
    }))
    .expect("a notification serializes")
}
