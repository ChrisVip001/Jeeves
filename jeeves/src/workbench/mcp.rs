//! Minimal MCP server management for General. Servers live in
//! `$JEEVES_HOME/general/mcp.json`; CLI commands talk to stdio or HTTP servers.
use jeeves_runtime::Store;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct McpServer {
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
}

#[derive(Default, Serialize, Deserialize)]
struct Config {
    #[serde(default)]
    servers: BTreeMap<String, McpServer>,
}

fn expand(value: &str) -> String {
    let mut out = String::new();
    let mut rest = value;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find('}') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let name = &after[..end];
        out.push_str(&std::env::var(name).unwrap_or_default());
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

fn config_path(directory: &Path) -> io::Result<std::path::PathBuf> {
    std::fs::create_dir_all(directory)?;
    Ok(directory.join("mcp.json"))
}

fn load(directory: &Path) -> io::Result<Config> {
    Store::load(config_path(directory)?)
}

fn update(directory: &Path, edit: impl FnOnce(&mut Config) -> bool) -> io::Result<bool> {
    Store::open(config_path(directory)?)?.update(|config| Ok(edit(config)))
}

pub fn list_servers(directory: &Path) -> io::Result<Vec<(String, McpServer)>> {
    Ok(load(directory)?.servers.into_iter().collect())
}

pub fn add_server(directory: &Path, name: &str, server: McpServer) -> io::Result<()> {
    if name.is_empty()
        || !name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "server name must contain letters, digits, '.', '-' or '_'",
        ));
    }
    update(directory, |config| {
        config.servers.insert(name.to_owned(), server);
        true
    })?;
    Ok(())
}

pub fn remove_server(directory: &Path, name: &str) -> io::Result<bool> {
    update(directory, |config| config.servers.remove(name).is_some())
}

fn error_message(error: &Value, fallback: &str) -> String {
    error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or(fallback)
        .to_owned()
}

fn decode_body(body: &str, id: u64) -> Option<Value> {
    if let Ok(value) = serde_json::from_str::<Value>(body)
        && value.get("id").and_then(Value::as_u64) == Some(id)
    {
        return Some(value);
    }
    for line in body.lines() {
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        if let Ok(value) = serde_json::from_str::<Value>(data.trim())
            && value.get("id").and_then(Value::as_u64) == Some(id)
        {
            return Some(value);
        }
    }
    None
}

async fn http_request(
    server: &McpServer,
    url: &str,
    id: u64,
    method: &str,
    params: Option<Value>,
) -> Result<Value, String> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|_| "could not build HTTP client".to_owned())?;
    let mut message = json!({"jsonrpc": "2.0", "id": id, "method": method});
    if let Some(params) = params {
        message["params"] = params;
    }
    let mut request = client
        .post(url)
        .header("Accept", "application/json, text/event-stream")
        .header("Content-Type", "application/json")
        .json(&message);
    for (name, value) in &server.headers {
        request = request.header(name, expand(value));
    }
    let response = request
        .send()
        .await
        .map_err(|error| format!("MCP request failed: {error}"))?;
    if !response.status().is_success() {
        return Err(format!(
            "MCP server returned HTTP {}",
            response.status().as_u16()
        ));
    }
    let text = response.text().await.map_err(|error| error.to_string())?;
    let value =
        decode_body(&text, id).ok_or_else(|| "MCP server sent no matching answer".to_owned())?;
    if let Some(error) = value.get("error") {
        return Err(error_message(error, "MCP request failed"));
    }
    Ok(value.get("result").cloned().unwrap_or(Value::Null))
}

async fn http_notify(server: &McpServer, url: &str, method: &str) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|_| "could not build HTTP client".to_owned())?;
    let message = json!({"jsonrpc": "2.0", "method": method});
    let mut request = client
        .post(url)
        .header("Content-Type", "application/json")
        .json(&message);
    for (name, value) in &server.headers {
        request = request.header(name, expand(value));
    }
    let _ = request.send().await;
    Ok(())
}

async fn run_http(
    server: &McpServer,
    method: &str,
    params: Option<Value>,
) -> Result<Value, String> {
    let raw = server
        .url
        .as_deref()
        .ok_or_else(|| "MCP server has no URL".to_owned())?;
    let url = expand(raw);
    if !jeeves_models::valid_endpoint_url(&url) {
        return Err("MCP URLs must use HTTPS or exact loopback HTTP".to_owned());
    }
    let _ = http_request(
        server,
        &url,
        1,
        "initialize",
        Some(json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": {"name": "jeeves-general", "version": env!("CARGO_PKG_VERSION")}
        })),
    )
    .await?;
    let _ = http_notify(server, &url, "notifications/initialized").await;
    let result = http_request(server, &url, 2, method, params).await?;
    Ok(result)
}

struct StdioSession {
    child: tokio::process::Child,
    stdin: tokio::process::ChildStdin,
    lines: tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    next_id: u64,
}

impl StdioSession {
    async fn start(server: &McpServer) -> Result<Self, String> {
        let command = server
            .command
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| "MCP server has no command".to_owned())?;
        let mut process = tokio::process::Command::new(command);
        process
            .env_clear()
            .envs(crate::shell_environment())
            .args(server.args.iter().map(|arg| expand(arg)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        for (name, value) in &server.env {
            process.env(name, expand(value));
        }
        let mut child = process
            .spawn()
            .map_err(|error| format!("could not start MCP server: {error}"))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "MCP stdin unavailable".to_owned())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "MCP stdout unavailable".to_owned())?;
        Ok(Self {
            child,
            stdin,
            lines: BufReader::new(stdout).lines(),
            next_id: 1,
        })
    }

    async fn request(&mut self, method: &str, params: Option<Value>) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        let mut message = json!({"jsonrpc": "2.0", "id": id, "method": method});
        if let Some(params) = params {
            message["params"] = params;
        }
        let mut text = serde_json::to_string(&message).map_err(|error| error.to_string())?;
        text.push('\n');
        self.stdin
            .write_all(text.as_bytes())
            .await
            .map_err(|_| "MCP server closed its input".to_owned())?;
        self.stdin
            .flush()
            .await
            .map_err(|_| "MCP server closed its input".to_owned())?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        loop {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            if left.is_zero() {
                return Err("MCP server timed out".to_owned());
            }
            let line = tokio::time::timeout(left, self.lines.next_line())
                .await
                .map_err(|_| "MCP server timed out".to_owned())?
                .map_err(|error| error.to_string())?
                .ok_or_else(|| "MCP server closed its output".to_owned())?;
            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if value.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            if let Some(error) = value.get("error") {
                return Err(error_message(error, "MCP request failed"));
            }
            return Ok(value.get("result").cloned().unwrap_or(Value::Null));
        }
    }

    async fn notify(&mut self, method: &str) -> Result<(), String> {
        let message = json!({"jsonrpc": "2.0", "method": method});
        let mut text = serde_json::to_string(&message).map_err(|error| error.to_string())?;
        text.push('\n');
        self.stdin
            .write_all(text.as_bytes())
            .await
            .map_err(|_| "MCP server closed its input".to_owned())?;
        self.stdin
            .flush()
            .await
            .map_err(|_| "MCP server closed its input".to_owned())
    }
}

impl Drop for StdioSession {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

fn server_key(directory: &Path, name: &str, server: &McpServer) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(directory.to_string_lossy().as_bytes());
    hasher.update([0]);
    hasher.update(name.as_bytes());
    hasher.update([0]);
    hasher.update(serde_json::to_vec(server).unwrap_or_default());
    format!("{:x}", hasher.finalize())
        .chars()
        .take(32)
        .collect()
}

/// Keep the socket path short (macOS limits Unix socket paths to 104 bytes)
/// while isolating it by uid and by the exact home/name/server specification.
fn socket_path(directory: &Path, name: &str, server: &McpServer) -> Result<PathBuf, String> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let uid = nix::unistd::getuid().as_raw();
    let dir = PathBuf::from(format!("/tmp/jeeves-mcp-{uid}"));
    if dir.exists() {
        let metadata = std::fs::symlink_metadata(&dir).map_err(|error| error.to_string())?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() || metadata.uid() != uid {
            return Err("unsafe MCP socket directory ownership".to_owned());
        }
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    } else {
        std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        let metadata = std::fs::symlink_metadata(&dir).map_err(|error| error.to_string())?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() || metadata.uid() != uid {
            return Err("unsafe MCP socket directory ownership".to_owned());
        }
    }
    Ok(dir.join(format!("{}.sock", server_key(directory, name, server))))
}

#[derive(serde::Serialize, serde::Deserialize)]
struct DaemonRequest {
    method: String,
    #[serde(default)]
    params: Option<Value>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct DaemonResponse {
    ok: bool,
    #[serde(default)]
    result: Option<Value>,
    #[serde(default)]
    error: Option<String>,
}

struct SocketGuard(PathBuf);
impl Drop for SocketGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

const INITIALIZE: &str = "initialize";

fn initialize_params() -> Value {
    json!({
        "protocolVersion": "2024-11-05",
        "capabilities": {},
        "clientInfo": {"name": "jeeves-general", "version": env!("CARGO_PKG_VERSION")}
    })
}

fn daemon_idle_seconds() -> u64 {
    std::env::var("JEEVES_MCP_DAEMON_IDLE_SECS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(300)
        .clamp(1, 3600)
}

/// Hidden CLI entry (`jeeves __mcp-daemon GENERAL_DIR NAME`) that owns one
/// persistent stdio MCP session and serves JSON-line requests over a private
/// Unix socket. A broken stdio connection terminates the daemon after reporting
/// the error so a side-effecting call is never silently replayed.
pub async fn daemon(general_dir: &str, name: &str) -> Result<i32, String> {
    let directory = Path::new(general_dir);
    let server = load(directory)
        .map_err(|error| error.to_string())?
        .servers
        .remove(name)
        .ok_or_else(|| format!("No MCP server named {name:?}."))?;
    if server.url.is_some() {
        return Err("MCP daemon only serves stdio servers".to_owned());
    }
    let socket = socket_path(directory, name, &server)?;
    if socket.exists() {
        if UnixStream::connect(&socket).await.is_ok() {
            return Ok(0);
        }
        let _ = std::fs::remove_file(&socket);
    }
    let listener =
        UnixListener::bind(&socket).map_err(|error| format!("bind MCP socket: {error}"))?;
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600));
    }
    let _guard = SocketGuard(socket.clone());
    let mut session = StdioSession::start(&server).await?;
    session
        .request(INITIALIZE, Some(initialize_params()))
        .await?;
    let _ = session.notify("notifications/initialized").await;
    let idle = Duration::from_secs(daemon_idle_seconds());
    loop {
        let Ok(Ok((stream, _))) = tokio::time::timeout(idle, listener.accept()).await else {
            break;
        };
        let (reader, mut writer) = stream.into_split();
        let mut lines = BufReader::new(reader).lines();
        let broken = loop {
            let line = match tokio::time::timeout(idle, lines.next_line()).await {
                Ok(Ok(Some(line))) => line,
                _ => break false,
            };
            let request: DaemonRequest = match serde_json::from_str(&line) {
                Ok(request) => request,
                Err(error) => {
                    let response = DaemonResponse {
                        ok: false,
                        result: None,
                        error: Some(format!("invalid MCP request: {error}")),
                    };
                    let _ = writer
                        .write_all(
                            format!("{}\n", serde_json::to_string(&response).unwrap_or_default())
                                .as_bytes(),
                        )
                        .await;
                    let _ = writer.flush().await;
                    break false;
                }
            };
            match session.request(&request.method, request.params).await {
                Ok(result) => {
                    let response = DaemonResponse {
                        ok: true,
                        result: Some(result),
                        error: None,
                    };
                    let mut text = serde_json::to_string(&response).unwrap_or_default();
                    text.push('\n');
                    if writer.write_all(text.as_bytes()).await.is_err()
                        || writer.flush().await.is_err()
                    {
                        break false;
                    }
                }
                Err(error) => {
                    let response = DaemonResponse {
                        ok: false,
                        result: None,
                        error: Some(error),
                    };
                    let mut text = serde_json::to_string(&response).unwrap_or_default();
                    text.push('\n');
                    let _ = writer.write_all(text.as_bytes()).await;
                    let _ = writer.flush().await;
                    break true;
                }
            }
        };
        if broken {
            // A stdio failure may have happened after transmission. Never
            // retry the request against a fresh server automatically.
            break;
        }
    }
    Ok(0)
}

async fn daemon_request(
    socket: &Path,
    method: &str,
    params: Option<Value>,
) -> Result<Value, String> {
    let mut stream = UnixStream::connect(socket)
        .await
        .map_err(|error| format!("MCP daemon connection failed: {error}"))?;
    let mut text = serde_json::to_string(&DaemonRequest {
        method: method.to_owned(),
        params,
    })
    .map_err(|error| error.to_string())?;
    text.push('\n');
    stream
        .write_all(text.as_bytes())
        .await
        .map_err(|error| format!("MCP daemon write failed: {error}"))?;
    stream
        .flush()
        .await
        .map_err(|error| format!("MCP daemon write failed: {error}"))?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    tokio::time::timeout(Duration::from_secs(75), reader.read_line(&mut line))
        .await
        .map_err(|_| "MCP server timed out".to_owned())?
        .map_err(|error| format!("MCP daemon read failed: {error}"))?;
    if line.trim().is_empty() {
        return Err("MCP daemon closed without an answer".to_owned());
    }
    let response: DaemonResponse = serde_json::from_str(line.trim())
        .map_err(|_| "MCP daemon sent an invalid answer".to_owned())?;
    if response.ok {
        Ok(response.result.unwrap_or(Value::Null))
    } else {
        Err(response
            .error
            .unwrap_or_else(|| "MCP request failed".to_owned()))
    }
}

async fn connect_or_start_daemon(
    directory: &Path,
    name: &str,
    socket: &Path,
) -> Result<(), String> {
    if UnixStream::connect(socket).await.is_ok() {
        return Ok(());
    }
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let general = directory
        .to_str()
        .ok_or_else(|| "MCP state directory is not valid UTF-8".to_owned())?;
    let log_dir = directory.join("mcp");
    std::fs::create_dir_all(&log_dir).map_err(|error| error.to_string())?;
    let log_path = log_dir.join(format!(
        "daemon-{}.log",
        name.chars()
            .map(
                |ch| if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                    ch
                } else {
                    '_'
                }
            )
            .collect::<String>()
    ));
    let log = std::fs::File::create(&log_path).ok();
    let mut command = tokio::process::Command::new(executable);
    command
        .args(["__mcp-daemon", general, name])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .process_group(0);
    if let Some(log) = log {
        let err = log.try_clone().ok();
        command.stdout(Stdio::from(log));
        command.stderr(err.map_or_else(Stdio::null, Stdio::from));
    } else {
        command.stdout(Stdio::null()).stderr(Stdio::null());
    }
    let _child = command
        .spawn()
        .map_err(|error| format!("could not start MCP daemon: {error}"))?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    loop {
        if UnixStream::connect(socket).await.is_ok() {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            let log = std::fs::read_to_string(&log_path).unwrap_or_default();
            return Err(format!(
                "MCP daemon did not become ready: {}",
                log.lines().rev().take(3).collect::<Vec<_>>().join(" | ")
            ));
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

async fn run_stdio(
    directory: &Path,
    name: &str,
    server: &McpServer,
    method: &str,
    params: Option<Value>,
) -> Result<Value, String> {
    let socket = socket_path(directory, name, server)?;
    connect_or_start_daemon(directory, name, &socket).await?;
    daemon_request(&socket, method, params).await
}

pub async fn tools(directory: &Path, name: &str, tool: Option<&str>) -> Result<Value, String> {
    let server = load(directory)
        .map_err(|error| error.to_string())?
        .servers
        .remove(name)
        .ok_or_else(|| format!("No MCP server named {name:?}."))?;
    if server.url.is_some() {
        run_http(&server, "tools/list", Some(json!({}))).await
    } else {
        run_stdio(directory, name, &server, "tools/list", Some(json!({}))).await
    }
    .and_then(|result| {
        let mut tools = result["tools"].as_array().cloned().unwrap_or_default();
        if let Some(tool) = tool {
            tools.retain(|item| item["name"].as_str() == Some(tool));
            if tools.is_empty() {
                return Err(format!("No tool named {tool:?}."));
            }
        }
        Ok(json!({"tools": tools}))
    })
}

pub async fn call(
    directory: &Path,
    name: &str,
    tool: &str,
    arguments: Value,
) -> Result<Value, String> {
    let server = load(directory)
        .map_err(|error| error.to_string())?
        .servers
        .remove(name)
        .ok_or_else(|| format!("No MCP server named {name:?}."))?;
    let params = json!({"name": tool, "arguments": arguments});
    if server.url.is_some() {
        run_http(&server, "tools/call", Some(params)).await
    } else {
        run_stdio(directory, name, &server, "tools/call", Some(params)).await
    }
}

fn parse_pairs(values: &[String]) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    for value in values {
        let Some((key, val)) = value.split_once('=') else {
            return Err(format!("{value:?} is not NAME=VALUE"));
        };
        out.insert(key.to_owned(), val.to_owned());
    }
    Ok(out)
}

fn read_stdin() -> Result<String, String> {
    use std::io::Read;
    let mut text = String::new();
    std::io::stdin()
        .read_to_string(&mut text)
        .map_err(|error| error.to_string())?;
    Ok(text)
}

/// Shared `mcp` subcommand for the CLI and the service executable.
pub async fn cli(host: &crate::GeneralHost, args: &[String]) -> Result<i32, String> {
    let action = args.first().map(String::as_str).unwrap_or("list");
    match action {
        "list" => {
            let servers = host.mcp_list()?;
            if args.iter().any(|arg| arg == "--json") {
                let items: Vec<Value> = servers
                    .iter()
                    .map(|(name, server)| json!({"name": name, "server": server}))
                    .collect();
                println!(
                    "{}",
                    serde_json::to_string_pretty(&items).unwrap_or_default()
                );
            } else if servers.is_empty() {
                println!(
                    "No MCP servers configured. Add one with `jeeves mcp add NAME -- COMMAND [ARGS...]` or `--url URL`."
                );
            } else {
                for (name, server) in servers {
                    if let Some(url) = server.url {
                        println!("{name}  {url}");
                    } else {
                        println!(
                            "{name}  {} {}",
                            server.command.unwrap_or_default(),
                            server.args.join(" ")
                        );
                    }
                }
            }
            Ok(0)
        }
        "add" => {
            let mut name = None;
            let mut server = McpServer::default();
            let mut index = 1;
            while index < args.len() {
                match args[index].as_str() {
                    "--" => {
                        let command = args.get(index + 1).cloned();
                        if let Some(command) = command {
                            server.command = Some(command);
                            server.args = args[index + 2..].to_vec();
                        }
                        break;
                    }
                    "--url" => {
                        index += 1;
                        server.url = Some(
                            args.get(index)
                                .cloned()
                                .ok_or_else(|| "--url needs a value".to_owned())?,
                        );
                    }
                    "--header" => {
                        index += 1;
                        let pair = args
                            .get(index)
                            .cloned()
                            .ok_or_else(|| "--header needs NAME=VALUE".to_owned())?;
                        let pairs = parse_pairs(&[pair])?;
                        server.headers.extend(pairs);
                    }
                    "--env" => {
                        index += 1;
                        let pair = args
                            .get(index)
                            .cloned()
                            .ok_or_else(|| "--env needs NAME=VALUE".to_owned())?;
                        let pairs = parse_pairs(&[pair])?;
                        server.env.extend(pairs);
                    }
                    other if other.starts_with('-') => {
                        return Err(format!("unknown mcp add option {other}"));
                    }
                    other => {
                        if name.is_some() {
                            return Err("unexpected extra argument in mcp add".to_owned());
                        }
                        name = Some(other.to_owned());
                    }
                }
                index += 1;
            }
            let Some(name) = name else {
                eprintln!(
                    "Usage: jeeves mcp add NAME [--env K=V] [--header K=V] [--url URL | -- COMMAND ...]"
                );
                return Ok(2);
            };
            if server.url.is_none() && server.command.is_none() {
                eprintln!("Give either --url URL or -- COMMAND [ARGS...].");
                return Ok(2);
            }
            host.mcp_add(&name, server)?;
            println!("Added MCP server {name}.");
            Ok(0)
        }
        "remove" | "rm" => {
            let Some(name) = args.get(1) else {
                eprintln!("Usage: jeeves mcp remove NAME");
                return Ok(2);
            };
            if host.mcp_remove(name)? {
                println!("Removed MCP server {name}.");
                Ok(0)
            } else {
                eprintln!("No MCP server named {name:?}.");
                Ok(1)
            }
        }
        "tools" => {
            let Some(name) = args.get(1) else {
                eprintln!("Usage: jeeves mcp tools NAME [TOOL] [--json]");
                return Ok(2);
            };
            let json_out = args.iter().any(|arg| arg == "--json");
            let tool = args
                .get(2)
                .filter(|value| !value.starts_with('-'))
                .map(String::as_str);
            let result = host.mcp_tools(name, tool).await?;
            let tools = result["tools"].as_array().cloned().unwrap_or_default();
            if json_out {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&tools).unwrap_or_default()
                );
            } else if let Some(tool_name) = tool {
                let Some(found) = tools
                    .iter()
                    .find(|item| item["name"].as_str() == Some(tool_name))
                else {
                    eprintln!("No tool named {tool_name:?} on {name}.");
                    return Ok(1);
                };
                println!("{}", found["name"].as_str().unwrap_or(""));
                println!("{}", found["description"].as_str().unwrap_or("").trim());
                println!(
                    "\nInput schema:\n{}",
                    serde_json::to_string_pretty(&found["inputSchema"]).unwrap_or_default()
                );
            } else {
                for tool in &tools {
                    let description = tool["description"]
                        .as_str()
                        .unwrap_or("")
                        .lines()
                        .next()
                        .unwrap_or("");
                    println!(
                        "{}  {}",
                        tool["name"].as_str().unwrap_or(""),
                        description.chars().take(160).collect::<String>()
                    );
                }
                if tools.is_empty() {
                    println!("{name} offers no tools.");
                }
            }
            Ok(0)
        }
        "call" => {
            let Some(name) = args.get(1) else {
                eprintln!("Usage: jeeves mcp call NAME TOOL JSON");
                return Ok(2);
            };
            let Some(tool) = args.get(2) else {
                eprintln!("Usage: jeeves mcp call NAME TOOL JSON");
                return Ok(2);
            };
            let raw = args.get(3).map(String::as_str).unwrap_or("{}");
            let raw = if raw == "-" {
                read_stdin()?
            } else {
                raw.to_owned()
            };
            let arguments: Value = serde_json::from_str(&raw)
                .map_err(|error| format!("arguments are not valid JSON: {error}"))?;
            if !arguments.is_object() {
                return Err("arguments must be a JSON object".to_owned());
            }
            let result = host.mcp_call(name, tool, arguments).await?;
            if args.iter().any(|arg| arg == "--json") {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&result).unwrap_or_default()
                );
            } else if let Some(parts) = result["content"].as_array() {
                for part in parts {
                    if let Some(text) = part["text"].as_str() {
                        println!("{text}");
                    } else if part["type"].as_str() == Some("image") {
                        println!("[image: {}]", part["mimeType"].as_str().unwrap_or("image"));
                    }
                }
            } else {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&result).unwrap_or_default()
                );
            }
            Ok(if result["isError"] == json!(true) {
                1
            } else {
                0
            })
        }
        other => {
            eprintln!("Unknown mcp action {other:?}");
            Ok(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn corrupt_config_is_reported_and_never_overwritten() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("mcp.json");
        let original = b"{not json\n";
        std::fs::write(&path, original)?;
        assert!(list_servers(dir.path()).is_err());
        let server = McpServer {
            command: Some("example".into()),
            ..Default::default()
        };
        assert!(add_server(dir.path(), "demo", server.clone()).is_err());
        assert!(remove_server(dir.path(), "demo").is_err());
        assert_eq!(std::fs::read(&path)?, original);
        assert!(tools(dir.path(), "demo", None).await.is_err());
        assert!(call(dir.path(), "demo", "ping", json!({})).await.is_err());
        Ok(())
    }

    #[test]
    fn concurrent_adds_persist_every_server_with_private_permissions() -> io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir()?;
        let root = dir.path().to_path_buf();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
        let mut threads = Vec::new();
        for index in 0..8 {
            let root = root.clone();
            let barrier = barrier.clone();
            threads.push(std::thread::spawn(move || {
                barrier.wait();
                add_server(
                    &root,
                    &format!("server-{index}"),
                    McpServer {
                        command: Some("example".into()),
                        args: vec![index.to_string()],
                        ..Default::default()
                    },
                )
            }));
        }
        for thread in threads {
            thread.join().unwrap()?;
        }
        let servers = list_servers(&root)?;
        assert_eq!(servers.len(), 8);
        assert_eq!(
            std::fs::metadata(root.join("mcp.json"))?
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert!(remove_server(&root, "server-3")?);
        assert!(!remove_server(&root, "server-3")?);
        assert_eq!(list_servers(&root)?.len(), 7);
        Ok(())
    }
}
