//! Minimal MCP server management for General. Servers live in
//! `$JEEVES_HOME/general/mcp.json`; CLI commands talk to stdio or HTTP servers.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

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
    let path = config_path(directory)?;
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok(serde_json::from_str(&text).unwrap_or_default()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Config::default()),
        Err(error) => Err(error),
    }
}

fn store(directory: &Path, config: &Config) -> io::Result<()> {
    let path = config_path(directory)?;
    let text = serde_json::to_vec_pretty(config)?;
    std::fs::write(path, text)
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
    let mut config = load(directory)?;
    config.servers.insert(name.to_owned(), server);
    store(directory, &config)
}

pub fn remove_server(directory: &Path, name: &str) -> io::Result<bool> {
    let mut config = load(directory)?;
    let removed = config.servers.remove(name).is_some();
    if removed {
        store(directory, &config)?;
    }
    Ok(removed)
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
    if !url.starts_with("https://")
        && !url.starts_with("http://127.0.0.1")
        && !url.starts_with("http://localhost")
        && !url.starts_with("http://[::1]")
    {
        return Err("MCP URLs must use HTTPS or loopback HTTP".to_owned());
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

async fn run_stdio(
    server: &McpServer,
    method: &str,
    params: Option<Value>,
) -> Result<Value, String> {
    let mut session = StdioSession::start(server).await?;
    session
        .request(
            "initialize",
            Some(json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {"name": "jeeves-general", "version": env!("CARGO_PKG_VERSION")}
            })),
        )
        .await?;
    let _ = session.notify("notifications/initialized").await;
    session.request(method, params).await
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
        run_stdio(&server, "tools/list", Some(json!({}))).await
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
        run_stdio(&server, "tools/call", Some(params)).await
    }
}
