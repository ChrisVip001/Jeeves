//! Runtime RPC client transports (HTTP/SSE to `jeeves-ops` or stdio to `jeeves app-server`).
use anyhow::{Result, anyhow};
use futures_util::StreamExt;
use jeeves_protocol::{
    ErrorObject, JSONRPC_VERSION, JsonRpcMessage, JsonRpcRequest, RequestId, ServerNotification,
    codes,
};
use reqwest::Client;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{Mutex, broadcast, oneshot};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Clone, Debug)]
pub struct RpcCallError {
    pub code: i32,
    pub message: String,
}

impl std::fmt::Display for RpcCallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RPC error ({}): {}", self.code, self.message)
    }
}

impl std::error::Error for RpcCallError {}

impl From<ErrorObject> for RpcCallError {
    fn from(value: ErrorObject) -> Self {
        Self {
            code: value.code,
            message: value.message,
        }
    }
}

pub trait RuntimeClient: Send + Sync {
    fn request<'a>(
        &'a self,
        method: &'a str,
        params: Value,
    ) -> BoxFuture<'a, std::result::Result<Value, RpcCallError>>;
    fn subscribe(&self) -> broadcast::Receiver<ServerNotification>;
}

/// Connects to an already-running `jeeves-ops` HTTP server (`/api/gateway/rpc` + `/api/events`).
pub struct HttpRuntimeClient {
    base: String,
    token: Option<String>,
    http: Client,
    next_id: AtomicI32,
    tx: broadcast::Sender<ServerNotification>,
}

impl HttpRuntimeClient {
    pub fn new(base: String, token: Option<String>) -> Arc<Self> {
        let base = base.trim_end_matches('/').to_string();
        let (tx, _) = broadcast::channel(256);
        let client = Arc::new(Self {
            base,
            token,
            http: Client::new(),
            next_id: AtomicI32::new(1),
            tx,
        });
        client.spawn_sse();
        client
    }

    fn spawn_sse(&self) {
        let url = format!("{}/api/events", self.base);
        let token = self.token.clone();
        let http = self.http.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            loop {
                let mut req = http.get(&url);
                if let Some(token) = &token {
                    req = req.bearer_auth(token);
                }
                if let Ok(resp) = req.send().await
                    && resp.status().is_success()
                {
                    let mut stream = resp.bytes_stream();
                    let mut buf = String::new();
                    while let Some(Ok(chunk)) = stream.next().await {
                        buf.push_str(&String::from_utf8_lossy(&chunk));
                        while let Some(pos) = buf.find('\n') {
                            let line = buf[..pos].trim_end_matches('\r').to_string();
                            buf.drain(..=pos);
                            if let Some(data) = line.strip_prefix("data:")
                                && let Ok(note) =
                                    serde_json::from_str::<ServerNotification>(data.trim())
                            {
                                let _ = tx.send(note);
                            }
                        }
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            }
        });
    }
}

impl RuntimeClient for HttpRuntimeClient {
    fn request<'a>(
        &'a self,
        method: &'a str,
        params: Value,
    ) -> BoxFuture<'a, std::result::Result<Value, RpcCallError>> {
        Box::pin(async move {
            let id = self.next_id.fetch_add(1, Ordering::Relaxed);
            let req_body = JsonRpcRequest {
                jsonrpc: JSONRPC_VERSION.into(),
                id: RequestId::Number(id),
                method: method.into(),
                params: Some(params),
            };
            let mut req = self
                .http
                .post(format!("{}/api/gateway/rpc", self.base))
                .json(&req_body);
            if let Some(token) = &self.token {
                req = req.bearer_auth(token);
            }
            let resp = req.send().await.map_err(|e| RpcCallError {
                code: codes::INTERNAL_ERROR,
                message: e.to_string(),
            })?;
            let body: Value = resp.json().await.map_err(|e| RpcCallError {
                code: codes::INTERNAL_ERROR,
                message: e.to_string(),
            })?;
            if let Some(err) = body.get("error")
                && !err.is_null()
                && let Ok(parsed) = serde_json::from_value::<ErrorObject>(err.clone())
            {
                return Err(parsed.into());
            }
            Ok(body.get("result").cloned().unwrap_or(Value::Null))
        })
    }

    fn subscribe(&self) -> broadcast::Receiver<ServerNotification> {
        self.tx.subscribe()
    }
}

type PendingMap = HashMap<i32, oneshot::Sender<std::result::Result<Value, RpcCallError>>>;

/// Spawns `jeeves app-server` over stdio NDJSON.
pub struct StdioRuntimeClient {
    stdin: Mutex<Option<tokio::process::ChildStdin>>,
    pending: Arc<Mutex<PendingMap>>,
    next_id: AtomicI32,
    tx: broadcast::Sender<ServerNotification>,
    child: Mutex<Child>,
}

impl StdioRuntimeClient {
    pub async fn spawn(
        command: &str,
        args: &[String],
        cwd: Option<&PathBuf>,
        env: &[(String, String)],
    ) -> Result<Arc<Self>> {
        let mut cmd = Command::new(command);
        cmd.args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true);
        if let Some(cwd) = cwd {
            cmd.current_dir(cwd);
        }
        for (k, v) in env {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn()?;
        let stdin = child.stdin.take().ok_or_else(|| anyhow!("missing stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("missing stdout"))?;
        let pending: Arc<Mutex<PendingMap>> = Arc::new(Mutex::new(HashMap::new()));
        let (tx, _) = broadcast::channel(256);

        let pending_reader = Arc::clone(&pending);
        let tx_reader = tx.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(value) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if value.get("method").and_then(Value::as_str) == Some("turn/notification")
                    && let Some(params) = value.get("params")
                    && let Ok(note) = serde_json::from_value::<ServerNotification>(params.clone())
                {
                    let _ = tx_reader.send(note);
                    continue;
                }
                if let Ok(msg) = serde_json::from_value::<JsonRpcMessage>(value) {
                    let (id, res) = match msg {
                        JsonRpcMessage::Response(ok) => (Some(ok.id), Ok(ok.result)),
                        JsonRpcMessage::Error(err) => (err.id, Err(err.error.into())),
                    };
                    if let Some(RequestId::Number(num)) = id
                        && let Some(waiter) = pending_reader.lock().await.remove(&num)
                    {
                        let _ = waiter.send(res);
                    }
                }
            }
        });

        Ok(Arc::new(Self {
            stdin: Mutex::new(Some(stdin)),
            pending,
            next_id: AtomicI32::new(1),
            tx,
            child: Mutex::new(child),
        }))
    }

    /// Closes the child's stdin and waits for it to exit: `jeeves app-server` treats end of
    /// input as "stop", so its memory worker and MCP servers shut down cleanly instead of being
    /// killed when this client is dropped.
    pub async fn shutdown(&self) -> Result<()> {
        self.stdin.lock().await.take();
        self.child.lock().await.wait().await?;
        Ok(())
    }
}

impl RuntimeClient for StdioRuntimeClient {
    fn request<'a>(
        &'a self,
        method: &'a str,
        params: Value,
    ) -> BoxFuture<'a, std::result::Result<Value, RpcCallError>> {
        Box::pin(async move {
            let id = self.next_id.fetch_add(1, Ordering::Relaxed);
            let (wait_tx, wait_rx) = oneshot::channel();
            self.pending.lock().await.insert(id, wait_tx);
            let req = json!({
                "jsonrpc": JSONRPC_VERSION,
                "id": id,
                "method": method,
                "params": params,
            });
            let mut line = serde_json::to_string(&req).map_err(|e| RpcCallError {
                code: codes::INTERNAL_ERROR,
                message: e.to_string(),
            })?;
            line.push('\n');
            {
                let mut guard = self.stdin.lock().await;
                let Some(stdin) = guard.as_mut() else {
                    self.pending.lock().await.remove(&id);
                    return Err(RpcCallError {
                        code: codes::INTERNAL_ERROR,
                        message: "app-server closed".into(),
                    });
                };
                if let Err(e) = stdin.write_all(line.as_bytes()).await {
                    self.pending.lock().await.remove(&id);
                    return Err(RpcCallError {
                        code: codes::INTERNAL_ERROR,
                        message: e.to_string(),
                    });
                }
                let _ = stdin.flush().await;
            }
            wait_rx.await.unwrap_or_else(|_| {
                Err(RpcCallError {
                    code: codes::INTERNAL_ERROR,
                    message: "app-server closed".into(),
                })
            })
        })
    }

    fn subscribe(&self) -> broadcast::Receiver<ServerNotification> {
        self.tx.subscribe()
    }
}
