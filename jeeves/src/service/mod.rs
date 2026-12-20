//! Self-developed local HTTP server and SSE bridge for the General web client.
use crate::codec::percent_decode;
use crate::{
    GeneralEvent, GeneralHost, GeneralSessionView, ProviderKind, ShellMode, TranscriptEntry,
};
use base64::Engine as _;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::TcpStream as StdTcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

mod assets;
use assets::*;
mod files;
use files::*;
mod git;
use git::*;
mod workspaces;
use workspaces::*;
mod sessions;
use sessions::*;
pub use sessions::{export_html, export_markdown};
mod connections;
mod signin;
use connections::*;
mod terminal;
use terminal::*;

const TICKET_TTL_S: u64 = 1800;
const TEXT_PREVIEW_MAX: usize = 300_000;
const DOWNLOAD_MAX: u64 = 100_000_000;
const IMAGE_PREVIEW_MAX: u64 = 6 * 1024 * 1024;

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn response(status: &str, content_type: &str, headers: &[(&str, &str)], body: &[u8]) -> Vec<u8> {
    let mut head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\nX-Content-Type-Options: nosniff\r\n",
        body.len()
    );
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    let mut out = head.into_bytes();
    out.extend_from_slice(body);
    out
}

fn json_response(status: &str, value: &Value) -> Vec<u8> {
    let body = serde_json::to_vec(value).unwrap_or_default();
    response(
        status,
        "application/json; charset=utf-8",
        &[("Cache-Control", "no-store")],
        &body,
    )
}

fn file_response(content_type: &str, body: &str) -> Vec<u8> {
    response(
        "200 OK",
        content_type,
        &[("Cache-Control", "no-cache")],
        body.as_bytes(),
    )
}

macro_rules! body_or_error {
    ($request:expr, |$body:ident| $value:expr $(,)?) => {
        match json_body($request) {
            Ok($body) => $value,
            Err(error) => bad(error),
        }
    };
}

fn reply(status: &str, value: Value) -> Vec<u8> {
    json_response(status, &value)
}

fn ok(value: Value) -> Vec<u8> {
    reply("200 OK", value)
}

fn fail(status: &str, error: impl ToString) -> Vec<u8> {
    reply(status, json!({"error": error.to_string()}))
}

fn bad(error: impl ToString) -> Vec<u8> {
    fail("400 Bad Request", error)
}

fn not_found(error: impl ToString) -> Vec<u8> {
    fail("404 Not Found", error)
}

fn conflict(error: impl ToString) -> Vec<u8> {
    fail("409 Conflict", error)
}

fn server_error(error: impl ToString) -> Vec<u8> {
    fail("500 Internal Server Error", error)
}

fn text_response(status: &str, body: &str) -> Vec<u8> {
    response(
        status,
        "text/plain; charset=utf-8",
        &[("Cache-Control", "no-store")],
        body.as_bytes(),
    )
}

struct Ticket {
    scope: String,
    expires: u64,
}

type EventItem = (u64, Value);
type EventReceiver = tokio::sync::broadcast::Receiver<EventItem>;

#[derive(Default)]
struct EventRing {
    next_seq: u64,
    events: VecDeque<(u64, Value)>,
    latest_turn: Option<EventItem>,
    replaced_history_at: u64,
}

#[derive(Default)]
struct EventHub {
    rings: HashMap<String, EventRing>,
    senders: HashMap<String, tokio::sync::broadcast::Sender<EventItem>>,
}

impl EventHub {
    fn publish(&mut self, session: &str, event: &Value) -> u64 {
        let ring = self.rings.entry(session.to_owned()).or_default();
        ring.next_seq += 1;
        let seq = ring.next_seq;
        let mut value = event.clone();
        if let Value::Object(map) = &mut value {
            map.insert("seq".to_owned(), json!(seq));
            map.insert("session".to_owned(), json!(session));
        }
        if value["type"] == "user" && value["n"].is_u64() {
            ring.latest_turn = Some((seq, value.clone()));
        } else if value["type"] == "history" {
            // A rewind can reuse turn numbers. Only replay starts after the replacement.
            ring.replaced_history_at = seq;
            ring.latest_turn = None;
        }
        ring.events.push_back((seq, value.clone()));
        while ring.events.len() > 1000 {
            ring.events.pop_front();
        }
        if let Some(sender) = self.senders.get(session) {
            let _ = sender.send((seq, value));
        }
        seq
    }

    fn history_cursor(&self, session: &str, next_turn: u64) -> u64 {
        let Some(ring) = self.rings.get(session) else {
            return 0;
        };
        ring.latest_turn
            .iter()
            .chain(&ring.events)
            .filter(|(seq, value)| {
                *seq > ring.replaced_history_at
                    && value["type"] == "user"
                    && value["n"].as_u64().is_some_and(|n| n >= next_turn)
            })
            .map(|(seq, _)| seq - 1)
            .min()
            .unwrap_or(ring.next_seq)
    }

    fn subscribe(
        &mut self,
        session: &str,
        after: Option<u64>,
    ) -> (u64, bool, Vec<EventItem>, EventReceiver) {
        let sender = self
            .senders
            .entry(session.to_owned())
            .or_insert_with(|| tokio::sync::broadcast::channel(512).0)
            .clone();
        let receiver = sender.subscribe();
        let Some(ring) = self.rings.get(session) else {
            return (0, after.is_some_and(|seq| seq > 0), Vec::new(), receiver);
        };
        let mut buffered = Vec::new();
        let mut gap = false;
        if let Some(after) = after {
            let first = ring.events.front().map_or(ring.next_seq, |(seq, _)| *seq);
            gap = after.saturating_add(1) < first || after > ring.next_seq;
            if let Some((seq, _)) = &ring.latest_turn
                && *seq > after
                && *seq < first
            {
                buffered.extend(ring.latest_turn.iter().cloned());
            }
            buffered.extend(ring.events.iter().filter(|(seq, _)| *seq > after).cloned());
        }
        (ring.next_seq, gap, buffered, receiver)
    }
}

fn publish_event(info: &ServerInfo, session: &str, event: Value) {
    if let Ok(mut hub) = info.events.lock() {
        hub.publish(session, &event);
    }
}

struct ServerInfo {
    token: String,
    port: u16,
    started: u64,
    tickets: Mutex<HashMap<String, Ticket>>,
    signins: Mutex<HashMap<String, signin::Attempt>>,
    events: Mutex<EventHub>,
    shutdown: AtomicBool,
    shutdown_notify: tokio::sync::Notify,
}

fn random_token() -> String {
    crate::identity::random_token().expect("secure randomness is required for the local service")
}

fn token_matches(candidate: &str, token: &str) -> bool {
    candidate.len() == token.len()
        && candidate
            .bytes()
            .zip(token.bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
}

fn valid_ticket_scope(scope: &str) -> bool {
    if scope == "/api/workbench/bootstrap.js" {
        return true;
    }
    let Some(rest) = scope.strip_prefix("/api/sessions/") else {
        return false;
    };
    let Some(id) = rest.strip_suffix('/') else {
        return false;
    };
    !id.is_empty()
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
}

fn issue_ticket(info: &ServerInfo, scope: &str) -> String {
    issue_ticket_with_held(info, scope, "")
}

fn issue_ticket_with_held(info: &ServerInfo, scope: &str, held: &str) -> String {
    if let Ok(mut tickets) = info.tickets.lock() {
        let now = now_secs();
        tickets.retain(|_, entry| entry.expires > now);
        if !held.is_empty()
            && let Some(entry) = tickets.get_mut(held)
            && entry.scope == scope
        {
            entry.expires = now + TICKET_TTL_S;
            return held.to_owned();
        }
        let ticket = random_token();
        tickets.insert(
            ticket.clone(),
            Ticket {
                scope: scope.to_owned(),
                expires: now + TICKET_TTL_S,
            },
        );
        return ticket;
    }
    random_token()
}

fn ticket_allows(info: &ServerInfo, ticket: &str, path: &str) -> bool {
    let Ok(tickets) = info.tickets.lock() else {
        return false;
    };
    let Some(entry) = tickets.get(ticket) else {
        return false;
    };
    entry.expires > now_secs() && path.starts_with(&entry.scope)
}

struct Request {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

async fn read_request(stream: &mut TcpStream) -> std::io::Result<Option<Request>> {
    let mut raw = Vec::new();
    let mut buffer = [0u8; 4096];
    let header_end = loop {
        let read = stream.read(&mut buffer).await?;
        if read == 0 {
            return Ok(None);
        }
        raw.extend_from_slice(&buffer[..read]);
        if raw.len() > 128 * 1024 {
            return Err(std::io::Error::other("request too large"));
        }
        if let Some(at) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
            break at;
        }
    };
    let head = String::from_utf8_lossy(&raw[..header_end]).into_owned();
    let mut lines = head.lines();
    let first = lines.next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("").to_owned();
    let path = parts.next().unwrap_or("/").to_owned();
    let mut headers = HashMap::new();
    let mut length = 0usize;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim().to_owned();
        if name == "content-length" {
            length = value.parse::<usize>().unwrap_or(0);
        }
        headers.insert(name, value);
    }
    if length > 64 * 1024 * 1024 {
        return Err(std::io::Error::other("request body too large"));
    }
    let body_start = header_end + 4;
    while raw.len() < body_start + length {
        let read = stream.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        raw.extend_from_slice(&buffer[..read]);
    }
    Ok(Some(Request {
        method,
        path,
        headers,
        body: raw[body_start..raw.len().min(body_start + length)].to_vec(),
    }))
}

fn json_body(request: &Request) -> Result<Value, String> {
    if request.body.is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_slice(&request.body).map_err(|error| format!("invalid JSON body: {error}"))
}

async fn write_all(stream: &mut TcpStream, bytes: &[u8]) {
    let _ = stream.write_all(bytes).await;
    let _ = stream.flush().await;
}

fn query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        if percent_decode(name) == key {
            return Some(percent_decode(value));
        }
    }
    None
}

fn host_header_ok(request: &Request, info: &ServerInfo) -> bool {
    let Some(host) = request.headers.get("host") else {
        return true;
    };
    let host = host.trim();
    let port = info.port;
    host == format!("127.0.0.1:{port}")
        || host == format!("localhost:{port}")
        || host == format!("[::1]:{port}")
        || (port == 80 && (host == "127.0.0.1" || host == "localhost"))
}

fn origin_ok(request: &Request, info: &ServerInfo) -> bool {
    let Some(origin) = request.headers.get("origin") else {
        return true;
    };
    let origin = origin.trim();
    let port = info.port;
    origin == format!("http://127.0.0.1:{port}") || origin == format!("http://localhost:{port}")
}

fn request_allowed(request: &Request, info: &ServerInfo, path: &str, query: &str) -> bool {
    if let Some(value) = request.headers.get("authorization")
        && let Some(token) = value.trim().strip_prefix("Bearer ")
        && token_matches(token.trim(), &info.token)
    {
        return true;
    }
    if let Some(value) = request.headers.get("x-jeeves-token")
        && token_matches(value.trim(), &info.token)
    {
        return true;
    }
    if request.method == "GET" {
        if query_param(query, "token").is_some_and(|token| token_matches(&token, &info.token)) {
            return true;
        }
        if let Some(ticket) = query_param(query, "ticket")
            && ticket_allows(info, &ticket, path)
        {
            return true;
        }
    }
    false
}

fn list_workspace(root: &Path) -> Vec<String> {
    const MAX_FILES: usize = 20_000;
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        if out.len() >= MAX_FILES || depth > 8 {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut items: Vec<_> = entries.flatten().collect();
        items.sort_by_key(|entry| entry.file_name());
        let mut subdirs = Vec::new();
        for entry in items {
            if out.len() >= MAX_FILES {
                break;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || matches!(name.as_str(), "node_modules" | "target") {
                continue;
            }
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let relative = path.strip_prefix(root).unwrap_or(&path);
            if kind.is_dir() {
                out.push(format!("{}/", relative.to_string_lossy()));
                subdirs.push((path, depth + 1));
            } else if kind.is_file() {
                out.push(relative.to_string_lossy().into_owned());
            }
        }
        for dir in subdirs.into_iter().rev() {
            stack.push(dir);
        }
    }
    out
}

fn key_ready(host: &GeneralHost, config: &crate::GeneralConfig) -> (String, bool) {
    match config.auth.as_str() {
        "none" => return (String::new(), true),
        "chatgpt" | "copilot" => return (String::new(), host.account_ready(&config.auth)),
        "google" => return (String::new(), host.account_ready("vertex")),
        _ => {}
    }
    let env_name = config
        .api_key_env
        .clone()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| config.provider.default_key_env().to_owned());
    let ready = std::env::var(&env_name)
        .ok()
        .is_some_and(|value| !value.trim().is_empty())
        || host.saved_keys().iter().any(|name| name == &env_name);
    (env_name, ready)
}

fn ui_changes_payload(mut value: Value) -> Value {
    let mut stats: HashMap<String, (u64, u64, bool)> = HashMap::new();
    let mut current = None;
    let mut hunk = false;
    for line in value["patch"].as_str().unwrap_or("").lines() {
        if let Some(header) = line.strip_prefix("diff --git ") {
            hunk = false;
            current = header.strip_prefix("a/").and_then(|names| {
                let (path, _) = names.split_once(" b/")?;
                Some(stats.entry(path.to_owned()).or_default())
            });
        } else if let Some(entry) = current.as_deref_mut() {
            if line.starts_with("@@ ") {
                hunk = true;
            } else if line.starts_with("Binary files ") {
                entry.2 = true;
            } else if hunk && line.starts_with('+') {
                entry.0 += 1;
            } else if hunk && line.starts_with('-') {
                entry.1 += 1;
            }
        }
    }
    if let Some(files) = value["files"].as_array_mut() {
        for file in files {
            let path = file["path"].as_str().unwrap_or("").to_owned();
            let raw_status = file["status"].as_str().unwrap_or("M").to_owned();
            let status = if raw_status.starts_with('R') || raw_status.starts_with('C') {
                "M".to_owned()
            } else {
                raw_status
                    .chars()
                    .next()
                    .map(|ch| ch.to_string())
                    .unwrap_or_else(|| "M".to_owned())
            };
            let (added, deleted, binary) = stats.get(&path).copied().unwrap_or((0, 0, false));
            file["status"] = json!(status);
            file["added"] = json!(added);
            file["deleted"] = json!(deleted);
            file["binary"] = json!(binary);
        }
    }
    if let Some(label) = value["label"].as_str() {
        let clipped: String = label.chars().take(200).collect();
        value["label"] = json!(clipped);
    }
    value
}

fn stable_hash(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn service_label(config: &crate::GeneralConfig) -> &'static str {
    if matches!(config.auth.as_str(), "chatgpt") {
        return "ChatGPT plan";
    }
    if config.auth == "copilot" {
        return "GitHub Copilot";
    }
    match config.provider {
        ProviderKind::Gpt => "OpenAI API",
        ProviderKind::DeepSeek => "DeepSeek API",
        ProviderKind::Anthropic => "Anthropic API",
        ProviderKind::Chat => "OpenAI-compatible API",
        ProviderKind::Vertex => "Google Vertex AI",
    }
}

fn ui_models_reply(host: &GeneralHost, config: &crate::GeneralConfig) -> Value {
    let mut base = models_for(host, config);
    let mut efforts = serde_json::Map::new();
    if let Some(list) = base["models"].as_array() {
        for item in list {
            if let Some(name) = item.as_str() {
                efforts.insert(name.to_owned(), json!(["low", "medium", "high"]));
            }
        }
    }
    let identity = format!(
        "{}|{}|{}|{}|{}",
        config.provider.as_str(),
        config.model,
        config.api_base.clone().unwrap_or_default(),
        config.api_key_env.clone().unwrap_or_default(),
        config.auth,
    );
    base["models_scope"] = json!(format!("{:x}", stable_hash(&identity)));
    base["efforts"] = Value::Object(efforts);
    base
}

fn ui_settings_payload(host: &GeneralHost, cwd: Option<&str>) -> Value {
    let settings = host.settings();
    let config = host.config();
    let (env_name, _) = key_ready(host, &config);
    let saved = host.saved_keys();
    let mut credentials = Vec::new();
    for (id, label) in [
        ("chatgpt", "ChatGPT"),
        ("copilot", "GitHub Copilot"),
        ("vertex", "Google Vertex AI"),
    ] {
        let ready = host.account_ready(id);
        credentials.push(json!({
            "id": id, "label": label, "name": label, "present": ready,
            "source": if ready { "sign-in" } else { "" },
            "detail": host.account_summary(id).unwrap_or_default(),
            "primary": id == "chatgpt",
        }));
    }
    for key_name in &saved {
        credentials.push(json!({
            "id": key_name,
            "label": key_name,
            "name": key_name,
            "present": true,
            "source": "saved",
            "detail": key_name,
            "primary": false,
        }));
    }
    if !env_name.is_empty()
        && std::env::var(&env_name).is_ok_and(|value| !value.trim().is_empty())
        && !saved.iter().any(|name| name == &env_name)
    {
        credentials.push(json!({
            "id": env_name,
            "label": env_name,
            "name": env_name,
            "present": true,
            "source": "environment",
            "detail": env_name,
            "primary": false,
        }));
    }
    let mcp: Vec<Value> = host
        .mcp_list()
        .unwrap_or_default()
        .into_iter()
        .map(|(name, server)| {
            let kind = if server.url.is_some() {
                "url"
            } else {
                "command"
            };
            let target = if let Some(url) = server.url.as_deref() {
                url.to_owned()
            } else {
                let mut line = server.command.clone().unwrap_or_default();
                for arg in &server.args {
                    line.push(' ');
                    line.push_str(arg);
                }
                line
            };
            json!({"name": name, "target": target, "kind": kind})
        })
        .collect();
    let mut skills = Vec::new();
    if let Some(cwd) = cwd.filter(|value| {
        !value.trim().is_empty() && host.project_trust(Path::new(value)) == Some(true)
    }) {
        for item in project_skills(Path::new(cwd)) {
            if item["kind"] == "skill" {
                skills.push(json!({
                    "name": item["name"],
                    "description": "",
                    "path": item["path"],
                    "model_invocation": true,
                }));
            }
        }
    }
    let home_agents = host.home().join("AGENTS.md");
    let instructions = home_agents
        .is_file()
        .then(|| home_agents.to_string_lossy().into_owned());
    let current = if matches!(config.auth.as_str(), "chatgpt" | "copilot") {
        config.auth.as_str()
    } else {
        match config.provider {
            ProviderKind::Gpt => "openai",
            ProviderKind::Anthropic => "anthropic",
            ProviderKind::DeepSeek => "deepseek",
            ProviderKind::Vertex => "vertex",
            ProviderKind::Chat => "custom",
        }
    };
    json!({
        "credentials": credentials,
        "provider": config.provider.as_str(),
        "model": config.model,
        "current": current,
        "gateway": config.gateway.is_some(),
        "api_base": config.api_base,
        "connection_name": connection_name(&config),
        "connection_credential": credential_overview(host, &config),
        "values": settings.value(),
        "mcp": mcp,
        "skills": skills,
        "instructions": instructions,
        "home": host.home().to_string_lossy(),
        "version": env!("CARGO_PKG_VERSION"),
        "paths": {
            "config": host.general_dir().join("config.json").to_string_lossy(),
            "sessions": host.general_dir().to_string_lossy(),
        },
    })
}

fn ui_row(host: &GeneralHost, meta: &crate::SessionMeta) -> Value {
    let project_path = session_project_path(meta);
    let project = if project_path.trim().is_empty() {
        "No project".to_owned()
    } else {
        Path::new(&project_path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| project_path.clone())
    };
    let updated = meta.updated_at / 1000;
    json!({
        "id": meta.id,
        "title": meta.title,
        "updated": updated,
        "asked": updated,
        "project": project,
        "branch": meta.worktree.as_ref().map(|worktree| worktree.branch.clone()).unwrap_or_default(),
        "calls": meta.model_calls,
        "busy": host.is_busy(&meta.id),
        "pinned": meta.pinned,
        "archived": meta.archived,
    })
}

fn copy_recursive(source: &Path, target: &Path) -> Result<(), String> {
    if source.is_dir() {
        std::fs::create_dir_all(target).map_err(|error| error.to_string())?;
        for entry in std::fs::read_dir(source).map_err(|error| error.to_string())? {
            let entry = entry.map_err(|error| error.to_string())?;
            let name = entry.file_name();
            if name == ".git" {
                continue;
            }
            copy_recursive(&entry.path(), &target.join(name))?;
        }
    } else {
        std::fs::copy(source, target).map_err(|error| error.to_string())?;
    }
    Ok(())
}

async fn handle(host: GeneralHost, info: Arc<ServerInfo>, mut stream: TcpStream) {
    let Ok(Some(request)) = read_request(&mut stream).await else {
        return;
    };
    if !host_header_ok(&request, &info) {
        write_all(
            &mut stream,
            &text_response("403 Forbidden", "Not this server's host.\n"),
        )
        .await;
        return;
    }
    if matches!(request.method.as_str(), "POST" | "DELETE" | "PATCH" | "PUT")
        && !origin_ok(&request, &info)
    {
        write_all(
            &mut stream,
            &reply("403 Forbidden", json!({"error": "This request did not come from General's own page.", "code": "forbidden"})),
        )
        .await;
        return;
    }
    let (path_only, query) = request
        .path
        .split_once('?')
        .unwrap_or((request.path.as_str(), ""));
    let segments_owned: Vec<String> = path_only
        .trim_start_matches('/')
        .split('/')
        .map(str::to_owned)
        .collect();
    let segments: Vec<&str> = segments_owned.iter().map(String::as_str).collect();
    let wants_static = request.method == "GET"
        && (matches!(segments.as_slice(), [""]) || static_asset(&segments).is_some());
    if wants_static {
        let response = if matches!(segments.as_slice(), [""]) {
            let theme = host.settings().web_theme;
            let page = if matches!(theme.as_str(), "light" | "dark") {
                INDEX.replacen(
                    "<html lang=\"en\">",
                    &format!("<html lang=\"en\" data-theme=\"{theme}\">"),
                    1,
                )
            } else {
                INDEX.to_owned()
            };
            response(
                "200 OK",
                "text/html; charset=utf-8",
                &[
                    ("Cache-Control", "no-cache"),
                    (
                        "Content-Security-Policy",
                        "default-src 'self'; img-src 'self' data: blob:; style-src 'self' 'unsafe-inline'; frame-src 'self' blob: http://127.0.0.1:* http://localhost:*; frame-ancestors 'none'",
                    ),
                ],
                page.as_bytes(),
            )
        } else {
            let Some((content_type, body)) = static_asset(&segments) else {
                return;
            };
            file_response(content_type, body)
        };
        write_all(&mut stream, &response).await;
        return;
    }
    let public_icon =
        request.method == "GET" && matches!(segments.as_slice(), ["api", "model-icons", _]);
    if !public_icon && !request_allowed(&request, &info, path_only, query) {
        if let ("GET", ["api", "tasks", id]) = (request.method.as_str(), segments.as_slice())
            && origin_ok(&request, &info)
            && query.is_empty()
            && let Some(token) = request
                .headers
                .get("authorization")
                .and_then(|value| value.strip_prefix("Bearer "))
        {
            let (id, token) = (id.to_string(), token.to_owned());
            let response =
                match tokio::task::spawn_blocking(move || host.device_task_view(&id, &token)).await
                {
                    Ok(Ok(view)) => ok(view),
                    Ok(Err(error)) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                        fail("403 Forbidden", "No current grant for this task.")
                    }
                    _ => server_error("Could not load task."),
                };
            write_all(&mut stream, &response).await;
            return;
        }
        write_all(
            &mut stream,
            &text_response(
                "403 Forbidden",
                "Open Jeeves with the address `jeeves web` printed; this one carries no sign-in.\n",
            ),
        )
        .await;
        return;
    }
    let response = route(&host, &info, &request, &segments, query, &mut stream).await;
    if let Some(response) = response {
        write_all(&mut stream, &response).await;
    }
}

async fn route(
    host: &GeneralHost,
    info: &Arc<ServerInfo>,
    request: &Request,
    segments: &[&str],
    query: &str,
    stream: &mut TcpStream,
) -> Option<Vec<u8>> {
    let response = match (request.method.as_str(), segments) {
        ("GET" | "POST", ["api", "tasks"]) | ("GET", ["api", "tasks", _]) => {
            let id = segments.get(2).map(|id| id.to_string());
            let body = if request.method == "POST" {
                match json_body(request) {
                    Ok(value) => Some(value),
                    Err(error) => return Some(bad(error)),
                }
            } else {
                None
            };
            let host = host.clone();
            match tokio::task::spawn_blocking(move || match body {
                Some(body) => host.task_request(body),
                None => host.task_view(id.as_deref()),
            })
            .await
            {
                Ok(Ok(view)) => ok(view),
                Ok(Err(error)) => match error.kind() {
                    std::io::ErrorKind::NotFound => not_found(error),
                    std::io::ErrorKind::AlreadyExists => conflict(error),
                    std::io::ErrorKind::InvalidInput => bad(error),
                    _ => server_error("Could not load task."),
                },
                Err(_) => server_error("Could not load task."),
            }
        }
        ("GET" | "POST", ["api", "follow-ups"]) => {
            let body = if request.method == "GET" {
                json!({"action":"list"})
            } else {
                match json_body(request) {
                    Ok(value) => value,
                    Err(e) => return Some(bad(e)),
                }
            };
            let host = host.clone();
            match tokio::task::spawn_blocking(move || host.follow_request(body)).await {
                Ok(Ok(view)) => ok(view),
                Ok(Err(e)) => bad(e),
                Err(_) => server_error("Could not load follow-ups."),
            }
        }
        ("GET", ["api", "ping"]) => ok(json!({
            "build": env!("CARGO_PKG_VERSION"),
            "version": env!("CARGO_PKG_VERSION"),
            "busy": host.any_busy(),
            "pid": std::process::id(),
            "started": info.started,
        })),
        ("GET", ["api", "model-icons", file])
            if file.ends_with(".svg")
                && file.len() > 4
                && file[..file.len() - 4]
                    .chars()
                    .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-') =>
        {
            match model_icon_svg(&file[..file.len() - 4]) {
                Some(svg) => response(
                    "200 OK",
                    "image/svg+xml",
                    &[
                        ("Cache-Control", "public, max-age=604800"),
                        (
                            "Content-Security-Policy",
                            "sandbox; default-src 'none'; style-src 'unsafe-inline'",
                        ),
                    ],
                    svg.as_bytes(),
                ),
                None => not_found("No such icon."),
            }
        }
        ("POST", ["api", "model-icons"]) => body_or_error!(request, |body| {
            let mut icons = serde_json::Map::new();
            if let Some(models) = body["models"].as_array() {
                for model in models.iter().take(1000).filter_map(Value::as_str) {
                    let slug = model_icon_for(model);
                    icons.insert(model.chars().take(200).collect(), json!(slug));
                }
            }
            ok(json!({"icons": Value::Object(icons)}))
        }),
        ("GET", ["api", "ticket"]) => {
            let scope = query_param(query, "scope").unwrap_or_default();
            if !valid_ticket_scope(&scope) {
                bad("That scope cannot receive a ticket.")
            } else {
                let held = query_param(query, "held").unwrap_or_default();
                ok(json!({
                    "ticket": issue_ticket_with_held(info, &scope, &held),
                    "expires_in": TICKET_TTL_S,
                }))
            }
        }
        ("GET", ["api", "workbench", "bootstrap.js"]) => {
            let values = crate::workbench::state::read_workbench_state(host.general_dir());
            let json = serde_json::to_string(&values).unwrap_or_else(|_| "{}".to_owned());
            let body = format!("window.jeevesSavedState={};", json.replace('<', "\\u003c"));
            response(
                "200 OK",
                "text/javascript; charset=utf-8",
                &[
                    ("Cache-Control", "no-store"),
                    ("X-Content-Type-Options", "nosniff"),
                ],
                body.as_bytes(),
            )
        }
        ("GET", ["api", "config"]) => {
            let config = host.config();
            let cwd = std::env::current_dir()
                .ok()
                .and_then(|path| path.canonicalize().ok())
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default();
            let (env_name, ready) = key_ready(host, &config);
            ok(json!({
                "cwd": cwd,
                "provider": config.provider.as_str(),
                "model": config.model,
                "effort": config.reasoning,
                "api_base": config.api_base,
                "key_env": env_name,
                "key_ready": ready,
                "auth": config.auth,
            }))
        }
        ("POST", ["api", "config"]) => body_or_error!(request, |body| {
            let provider_value = body["provider"].as_str().unwrap_or("").trim();
            let provider = ProviderKind::parse(provider_value);
            if !provider_value.is_empty() && provider.is_none() {
                bad("unknown provider")
            } else {
                let model = body["model"].as_str().unwrap_or("").trim().to_owned();
                let reasoning = body["reasoning"].as_str().unwrap_or("").trim().to_owned();
                if !reasoning.is_empty() && !matches!(reasoning.as_str(), "low" | "medium" | "high")
                {
                    bad("reasoning must be low, medium or high")
                } else {
                    let api_base = body["api_base"].as_str().unwrap_or("").trim().to_owned();
                    let api_key_env = body["api_key_env"].as_str().unwrap_or("").trim().to_owned();
                    let has_api_base = body.get("api_base").is_some();
                    let has_api_key_env = body.get("api_key_env").is_some();
                    let session_id = body["sessionId"].as_str().map(str::to_owned);
                    match host.configure(|config| {
                        if let Some(provider) = provider {
                            config.provider = provider;
                        }
                        if !model.is_empty() {
                            config.model = model;
                        } else if provider.is_some() {
                            config.model = config.provider.default_model().to_owned();
                        }
                        if !reasoning.is_empty() {
                            config.reasoning = reasoning;
                        }
                        // Partial updates keep the other connection fields.
                        if has_api_base {
                            config.api_base = (!api_base.is_empty()).then_some(api_base);
                        }
                        if has_api_key_env {
                            config.api_key_env = (!api_key_env.is_empty()).then_some(api_key_env);
                        }
                    }) {
                        Ok(config) => {
                            if let Some(session_id) = &session_id {
                                let snapshot = config.clone();
                                let _ = host
                                    .update_session_config(session_id, move |session| {
                                        *session = snapshot;
                                    })
                                    .await;
                            }
                            ok(json!({
                                "provider": config.provider.as_str(),
                                "model": config.model,
                                "reasoning": config.reasoning,
                                "api_base": config.api_base,
                                "api_key_env": config.api_key_env,
                            }))
                        }
                        Err(error) => server_error(error.to_string()),
                    }
                }
            }
        }),
        ("GET", ["api", "login"]) => {
            signin::status(info, &query_param(query, "id").unwrap_or_default())
        }
        ("POST", ["api", "login", "cancel"]) => body_or_error!(request, |body| {
            signin::cancel(info, body["id"].as_str().unwrap_or_default())
        }),
        ("POST", ["api", "login"]) => body_or_error!(request, |body| {
            let service = body["service"].as_str().unwrap_or("").trim();
            let key = body["key"].as_str().unwrap_or("").trim();
            let env = body["api_key_env"].as_str().unwrap_or("").trim();
            let provider_value = body["provider"].as_str().unwrap_or("").trim();
            if matches!(service, "chatgpt" | "copilot" | "vertex") {
                if !key.is_empty() {
                    bad("Account sign-in does not accept an API key")
                } else {
                    signin::start(host.clone(), info, service, &body)
                }
            } else {
                let env = if env.is_empty() {
                    let provider = ProviderKind::parse(if provider_value.is_empty() {
                        "openai"
                    } else {
                        provider_value
                    })
                    .unwrap_or(ProviderKind::Gpt);
                    provider.default_key_env().to_owned()
                } else {
                    env.to_owned()
                };
                if key.is_empty() {
                    bad("key is required")
                } else {
                    match host.save_key(&env, key) {
                        Ok(()) => ok(json!({"ok": true, "api_key_env": env})),
                        Err(error) => server_error(error.to_string()),
                    }
                }
            }
        }),
        ("POST", ["api", "provider"]) => body_or_error!(request, |body| {
            let service = body["service"]
                .as_str()
                .or_else(|| body["provider"].as_str())
                .unwrap_or("")
                .trim();
            match ProviderKind::parse(service) {
                Some(provider) => match host.configure(|config| {
                    config.provider = provider;
                    config.model = provider.default_model().to_owned();
                }) {
                    Ok(config) => {
                        ok(json!({"provider": config.provider.as_str(), "model": config.model}))
                    }
                    Err(error) => server_error(error.to_string()),
                },
                None => bad("unknown provider"),
            }
        }),
        ("POST", ["api", "logout"]) => body_or_error!(request, |body| {
            let service = body["service"].as_str().unwrap_or("").trim();
            let removed = if service.to_ascii_uppercase().ends_with("_KEY") {
                host.remove_key(service).unwrap_or(false)
            } else if matches!(service, "chatgpt" | "copilot" | "vertex" | "google") {
                let service = if service == "google" {
                    "vertex"
                } else {
                    service
                };
                signin::stop_service(info, service);
                host.remove_account(service).unwrap_or(false)
            } else if let Some(provider) = ProviderKind::parse(service) {
                host.remove_key(provider.default_key_env()).unwrap_or(false)
            } else {
                false
            };
            ok(json!({"ok": removed}))
        }),
        ("GET", ["api", "settings"]) => {
            let cwd = query_param(query, "cwd");
            ok(ui_settings_payload(host, cwd.as_deref()))
        }
        ("POST", ["api", "settings"]) => body_or_error!(request, |body| {
            let key = body["key"].as_str().unwrap_or("");
            let value = body.get("value").filter(|value| !value.is_null());
            match host.save_setting(key, value) {
                Ok(_) => {
                    let cwd = body["cwd"].as_str().map(str::to_owned);
                    ok(ui_settings_payload(host, cwd.as_deref()))
                }
                Err(error) => bad(error),
            }
        }),
        ("GET", ["api", "state"]) => {
            let no_project = query_param(query, "no_project").as_deref() == Some("1");
            let active = if no_project {
                None
            } else {
                Some(
                    query_param(query, "cwd")
                        .or_else(|| query_param(query, "path"))
                        .unwrap_or_else(|| {
                            std::env::current_dir()
                                .ok()
                                .and_then(|path| path.canonicalize().ok())
                                .map(|path| path.to_string_lossy().into_owned())
                                .unwrap_or_default()
                        }),
                )
            };
            ok(overview(host, active.as_deref()).await)
        }
        ("GET", ["api", "archived"]) => {
            let no_project = query_param(query, "no_project").as_deref() == Some("1");
            let path = query_param(query, "path").unwrap_or_default();
            let sessions = host.list_sessions().await.unwrap_or_default();
            let hits: Vec<Value> = sessions
                .iter()
                .filter(|meta| {
                    meta.archived
                        && if no_project {
                            meta.cwd.trim().is_empty()
                        } else {
                            session_project_path(meta) == path
                        }
                })
                .map(|meta| ui_row(host, meta))
                .collect();
            ok(json!({"hits": hits}))
        }
        ("POST", ["api", "projects"]) => body_or_error!(request, |body| {
            let raw_path = body["path"].as_str().unwrap_or("").trim().to_owned();
            let remove = body["remove"].as_bool().unwrap_or(false);
            let action = match body["action"].as_str().unwrap_or("").trim() {
                "" if remove => "hide",
                "" => "add",
                value => value,
            };
            if raw_path.is_empty() {
                bad("path is required")
            } else {
                let path = canonical_path_string(&raw_path);
                let result = if matches!(action, "trust" | "untrust") {
                    match host.set_project_trust(Path::new(&raw_path), action == "trust") {
                        Ok(prefs) => Ok(prefs),
                        Err(e) => return Some(bad(e)),
                    }
                } else {
                    host.update_workspace_prefs(|prefs| {
                        prefs.pinned = prefs
                            .pinned
                            .iter()
                            .map(|item| canonical_path_string(item))
                            .collect();
                        prefs.hidden = prefs
                            .hidden
                            .iter()
                            .map(|item| canonical_path_string(item))
                            .collect();
                        // A folder may now be a symlink. A sidebar edit must never
                        // transfer an earlier grant to a different directory.
                        match action {
                            "pin" | "add" => {
                                if !prefs.pinned.iter().any(|item| item == &path) {
                                    prefs.pinned.push(path.clone());
                                }
                                prefs.hidden.retain(|item| item != &path);
                            }
                            "unpin" => prefs.pinned.retain(|item| item != &path),
                            "hide" => {
                                prefs.pinned.retain(|item| item != &path);
                                if !prefs.hidden.iter().any(|item| item == &path) {
                                    prefs.hidden.push(path.clone());
                                }
                            }
                            "show" => prefs.hidden.retain(|item| item != &path),
                            "remove" => {
                                prefs.pinned.retain(|item| item != &path);
                                prefs.hidden.retain(|item| item != &path);
                                prefs.trusted.remove(&path);
                            }
                            _ => {}
                        }
                    })
                };
                match result {
                    Ok(prefs) => ok(json!({
                        "ok": true,
                        "path": path,
                        "prefs": prefs,
                    })),
                    Err(error) => server_error(error),
                }
            }
        }),
        ("POST", ["api", "trust"]) => body_or_error!(request, |body| {
            let raw = body["cwd"].as_str().unwrap_or("").trim().to_owned();
            let Some(trusted) = body["trusted"].as_bool() else {
                return Some(bad("trusted must be a boolean"));
            };
            if raw.is_empty() {
                bad("cwd is required")
            } else {
                match host.set_project_trust(Path::new(&raw), trusted) {
                    Ok(_) => ok(json!({"ok":true,"trusted":trusted})),
                    Err(error) => bad(error),
                }
            }
        }),
        ("GET", ["api", "search"]) => {
            let q = query_param(query, "q").unwrap_or_default();
            let hits: Vec<Value> = host
                .search_sessions(&q.chars().take(200).collect::<String>())
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|meta| {
                    let mut row = ui_row(host, &meta);
                    row["line"] = json!("");
                    row
                })
                .collect();
            let needle = q.to_lowercase();
            let state = overview(host, None).await;
            let projects: Vec<Value> = state["projects"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter(|project| {
                    needle.is_empty()
                        || project["name"]
                            .as_str()
                            .unwrap_or("")
                            .to_lowercase()
                            .contains(&needle)
                        || project["path"]
                            .as_str()
                            .unwrap_or("")
                            .to_lowercase()
                            .contains(&needle)
                })
                .map(|project| {
                    json!({
                        "path": project["path"],
                        "name": project["name"],
                        "count": project["count"],
                    })
                })
                .collect();
            ok(json!({"hits": hits, "projects": projects}))
        }
        ("GET", ["api", "files"]) => {
            let cwd = query_param(query, "cwd").unwrap_or_default();
            ok(ws_files_for(
                &cwd,
                &query_param(query, "q").unwrap_or_default(),
            ))
        }
        ("GET", ["api", "commands"]) => {
            let session_id = query_param(query, "session");
            let cwd = match session_id.as_deref() {
                Some(id) => host
                    .session_meta(id)
                    .ok()
                    .flatten()
                    .map(|meta| PathBuf::from(meta.cwd))
                    .unwrap_or_else(|| {
                        PathBuf::from(query_param(query, "cwd").unwrap_or_default())
                    }),
                None => PathBuf::from(query_param(query, "cwd").unwrap_or_default()),
            };
            let page_commands = [
                "new", "model", "effort", "diff", "undo", "rewind", "context", "rename", "export",
                "copy", "mcp", "skills", "login", "settings", "help", "pin", "archive",
            ];
            let items = if host.project_trust(&cwd) == Some(true) {
                project_skills(&cwd)
            } else {
                Vec::new()
            };
            let mut commands: Vec<Value> = page_commands
                .iter()
                .map(|name| json!({"name": name, "description": "", "kind": "page", "page": true}))
                .collect();
            for item in &items {
                if item["kind"] == "command" {
                    commands.push(json!({
                        "name": item["name"],
                        "description": "",
                        "kind": "command",
                        "page": false,
                        "path": item["path"],
                    }));
                }
            }
            ok(json!({"commands": commands, "skills": items}))
        }
        ("GET", ["api", "models"]) => {
            let config = query_param(query, "connection")
                .filter(|id| !id.is_empty())
                .and_then(|id| connection_by_id(host, &id))
                .unwrap_or_else(|| host.config());
            ok(ui_models_reply(host, &config))
        }
        ("GET", ["api", "sessions"]) => match host.list_sessions().await {
            Ok(items) => ok(json!(items)),
            Err(error) => server_error(error),
        },
        ("POST", ["api", "sessions"]) => body_or_error!(request, |body| {
            let cwd = body["cwd"].as_str().unwrap_or("").trim();
            let title = body["title"].as_str();
            let shell = match body.get("shell") {
                None => ShellMode::Native,
                Some(value) => match serde_json::from_value::<ShellMode>(value.clone()) {
                    Ok(mode) => mode,
                    Err(_) => return Some(bad("Invalid shell mode.")),
                },
            };
            let workspace = body["workspace"].as_bool() == Some(true)
                || (cwd.is_empty() && body["no_project"].as_bool() == Some(true));
            if !workspace
                && !cwd.is_empty()
                && host.project_trust(Path::new(cwd)).is_none()
                && !project_skills(Path::new(cwd)).is_empty()
            {
                return Some(reply(
                    "409 Conflict",
                    json!({"code":"needs_trust", "project":cwd,
                    "error":"Choose whether to load project instructions."}),
                ));
            }
            let result = if let Some(worktree) = body.get("worktree").filter(|v| v.is_object()) {
                if shell == ShellMode::Isolated {
                    Err("Select an existing folder for an isolated session.".to_owned())
                } else if cwd.is_empty() {
                    Err("Select a project folder before creating a worktree.".to_owned())
                } else {
                    let branch = worktree["branch"].as_str().unwrap_or("");
                    let base = worktree["base"].as_str();
                    host.create_worktree_session(Path::new(cwd), branch, base)
                        .await
                }
            } else if workspace {
                host.create_workspace_with_shell(title, shell).await
            } else {
                let cwd = if cwd.is_empty() {
                    std::env::current_dir().unwrap_or_default()
                } else {
                    PathBuf::from(cwd)
                };
                host.create_session_with_shell(&cwd, title, shell).await
            };
            match result {
                Ok(view) => {
                    let id = view.meta.id.clone();
                    let mut value = serde_json::to_value(&view).unwrap_or_default();
                    if let Some(map) = value.as_object_mut() {
                        map.insert("id".to_owned(), json!(id));
                    }
                    reply("201 Created", value)
                }
                Err(error) => bad(error),
            }
        }),
        ("GET", ["api", "sessions", id]) => match host.session_snapshot(id).await {
            Ok((view, config, extras)) => {
                if query_param(query, "history").as_deref() == Some("sent") {
                    ok(json!({"sent": ui_sent_texts(&view), "older": null}))
                } else {
                    let state = ui_state_from_snapshot(host, &view, &config, &extras);
                    let history = ui_history_from_view(&view, &extras);
                    let event_after = match info.events.lock() {
                        Ok(hub) => {
                            hub.history_cursor(id, extras["next_turn"].as_u64().unwrap_or(0))
                        }
                        Err(_) => return Some(server_error("event hub unavailable")),
                    };
                    let ticket = issue_ticket(info, &format!("/api/sessions/{id}/"));
                    ok(json!({
                        "state": state,
                        "history": history,
                        "event_after": event_after,
                        "older": null,
                        "previews": [],
                        "asset_ticket": ticket,
                        "asset_ticket_expires_in": TICKET_TTL_S,
                        "meta": view.meta,
                        "transcript": view.transcript,
                        "extras": extras,
                    }))
                }
            }
            Err(error) => not_found(error),
        },
        ("DELETE", ["api", "sessions", id]) => match host.delete_session(id).await {
            Ok(()) => ok(json!({"ok": true})),
            Err(error) => not_found(error),
        },
        ("POST", ["api", "sessions", id, "delete"]) => match host.delete_session(id).await {
            Ok(()) => ok(json!({"ok": true})),
            Err(error) => not_found(error),
        },
        ("PATCH", ["api", "sessions", id]) => body_or_error!(request, |body| {
            let title = body["title"].as_str().unwrap_or("");
            match host.rename_session(id, title).await {
                Ok(view) => {
                    publish_event(info, id, json!({"type": "title", "title": view.meta.title}));
                    ok(serde_json::to_value(view).unwrap_or_default())
                }
                Err(error) => bad(error),
            }
        }),
        ("GET", ["api", "sessions", id, "extras"]) => match host.session_extras(id).await {
            Ok(extras) => ok(extras),
            Err(error) => not_found(error),
        },
        ("POST", ["api", "sessions", id, "title"]) => body_or_error!(request, |body| {
            let title = body["title"].as_str().unwrap_or("").trim();
            match host.rename_session(id, title).await {
                Ok(view) => {
                    publish_event(info, id, json!({"type": "title", "title": view.meta.title}));
                    let state = ui_state(host, id).await.unwrap_or(Value::Null);
                    ok(json!({"state": state}))
                }
                Err(error) => bad(error),
            }
        }),
        ("POST", ["api", "sessions", id, "flag"]) => body_or_error!(request, |body| {
            let name = body["name"].as_str().unwrap_or("");
            let on = body["on"].as_bool().unwrap_or(false);
            match host.set_flag(id, name, on).await {
                Ok(_) => {
                    let state = ui_state(host, id).await.unwrap_or(Value::Null);
                    publish_event(info, id, json!({"type": "flags", "state": state}));
                    ok(json!({"state": state}))
                }
                Err(error) => bad(error),
            }
        }),
        ("POST", ["api", "sessions", id, "interrupt"]) => {
            let stopped = host.interrupt(id);
            if stopped {
                publish_event(info, id, json!({"type": "stopping"}));
            }
            ok(json!({"ok": stopped}))
        }
        ("POST", ["api", "sessions", id, "unqueue"]) => body_or_error!(request, |body| {
            let text = body["text"].as_str().unwrap_or("");
            let removed = match body["mode"].as_str() {
                Some("queue") => host.unqueue_message(id, text, true),
                Some("steer") => host.unqueue_message(id, text, false),
                Some(_) => return Some(bad("Unknown message mode.")),
                None => host.unqueue(id, text),
            };
            let queue = ui_queue(host, id);
            publish_event(
                info,
                id,
                json!({"type": "queue_changed", "queued_messages": queue}),
            );
            ok(json!({"removed": removed, "queued_messages": queue}))
        }),
        ("GET", ["api", "sessions", id, "context"]) => match host.context(id).await {
            Ok(mut context) => {
                if let Ok(detail) = host.context_detail(id).await
                    && let (Some(target), Some(extra)) =
                        (context.as_object_mut(), detail.as_object())
                {
                    for (key, value) in extra {
                        target.entry(key.clone()).or_insert_with(|| value.clone());
                    }
                }
                if query_param(query, "raw").as_deref() == Some("1")
                    && let Ok(raw) = host.context_raw(id).await
                    && let Some(target) = context.as_object_mut()
                {
                    target.insert("raw_state".to_owned(), raw["state"].clone());
                    target.insert("raw_prompt".to_owned(), raw["prompt"].clone());
                }
                if let Some(target) = context.as_object_mut() {
                    target.insert(
                        "path".to_owned(),
                        json!(
                            host.general_dir()
                                .join("sessions")
                                .join(id)
                                .join("context.json")
                                .to_string_lossy()
                        ),
                    );
                }
                ok(context)
            }
            Err(error) => not_found(error),
        },
        ("POST", ["api", "sessions", id, "context"]) => {
            body_or_error!(request, |body| match host.context_action(id, &body).await {
                Ok(result) => {
                    publish_event(info, id, json!({"type": "state"}));
                    ok(result)
                }
                Err(error) => bad(error),
            })
        }
        ("GET", ["api", "sessions", id, "events"]) => {
            let state = match ui_state(host, id).await {
                Ok(state) => state,
                Err(error) => return Some(not_found(error)),
            };
            let last = request
                .headers
                .get("last-event-id")
                .and_then(|value| value.trim().parse::<u64>().ok())
                .or_else(|| query_param(query, "after").and_then(|value| value.parse().ok()));
            let (cursor, gap, buffered, mut receiver) = match info.events.lock() {
                Ok(mut hub) => hub.subscribe(id, last),
                Err(_) => {
                    return Some(server_error("event hub unavailable"));
                }
            };
            let headers = b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nCache-Control: no-store\r\nConnection: close\r\nX-Accel-Buffering: no\r\n\r\n";
            if stream.write_all(headers).await.is_err() {
                return None;
            }
            let hello = json!({
                "type": "hello",
                "seq": cursor,
                "resumed": last.is_some(),
                "gap": gap,
                "state": state,
                "asset_ticket": issue_ticket(info, &format!("/api/sessions/{id}/")),
                "asset_ticket_expires_in": TICKET_TTL_S,
            });
            let packet = format!("data: {}\n\n", hello);
            if stream.write_all(packet.as_bytes()).await.is_err() {
                return None;
            }
            for (seq, value) in buffered {
                let packet = format!(
                    "id: {seq}\ndata: {}\n\n",
                    serde_json::to_string(&value).unwrap_or_default()
                );
                if stream.write_all(packet.as_bytes()).await.is_err() {
                    return None;
                }
            }
            let mut ping = tokio::time::interval(Duration::from_secs(15));
            ping.tick().await;
            loop {
                tokio::select! {
                    received = receiver.recv() => {
                        match received {
                            Ok((seq, value)) => {
                                let packet = format!(
                                    "id: {seq}\ndata: {}\n\n",
                                    serde_json::to_string(&value).unwrap_or_default()
                                );
                                if stream.write_all(packet.as_bytes()).await.is_err() {
                                    break;
                                }
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => break,
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        }
                    }
                    _ = ping.tick() => {
                        if stream.write_all(b": ping\n\n").await.is_err() {
                            break;
                        }
                    }
                }
            }
            return None;
        }
        ("GET", ["api", "sessions", id, "changes"]) => match host.changes(id).await {
            Ok(changes) => ok(ui_changes_payload(changes)),
            Err(error) => bad(error),
        },
        ("GET", ["api", "sessions", id, "rewind-preview"]) => {
            let Ok(n) = query_param(query, "n")
                .map(|v| v.parse::<u64>())
                .transpose()
            else {
                return Some(bad("Invalid turn number."));
            };
            match host.rewind_preview(id, n).await {
                Ok(preview) => ok(preview),
                Err(error) => bad(error),
            }
        }
        ("POST", ["api", "sessions", id, "rewind"]) => body_or_error!(request, |body| {
            let RewindRequest {
                n,
                what,
                force,
                plan,
            } = match RewindRequest::parse(&body) {
                Ok(request) => request,
                Err(error) => return Some(bad(error)),
            };
            match host.rewind_checked(id, n, what, force, plan).await {
                Ok(mut result) => {
                    let mut state = ui_state(host, id).await.unwrap_or(Value::Null);
                    let history = match host.session(id).await {
                        Ok(view) => {
                            if let Some(map) = state.as_object_mut() {
                                map.insert(
                                    "transcript".to_owned(),
                                    serde_json::to_value(&view.transcript)
                                        .unwrap_or_else(|_| json!([])),
                                );
                            }
                            let extras = host.session_extras(id).await.unwrap_or_default();
                            Value::Array(ui_history_from_view(&view, &extras))
                        }
                        Err(_) => json!([]),
                    };
                    if let Some(map) = result.as_object_mut() {
                        map.insert("state".to_owned(), state.clone());
                        map.insert("history".to_owned(), history);
                        map.insert("pictures".to_owned(), json!([]));
                    }
                    publish_event(
                        info,
                        id,
                        json!({"type": "history", "history": result["history"].clone(), "state": state}),
                    );
                    ok(result)
                }
                Err(error) => bad(error),
            }
        }),
        ("POST", ["api", "sessions", id, "branch"]) => body_or_error!(request, |body| {
            let Some(n) = body["n"].as_u64() else {
                return Some(bad("n is required"));
            };
            match host.branch_at(id, n).await {
                Ok(view) => {
                    publish_event(info, id, json!({"type": "state"}));
                    let branch_id = view.meta.id.clone();
                    let mut value = serde_json::to_value(view).unwrap_or_default();
                    if let Some(map) = value.as_object_mut() {
                        map.insert("id".to_owned(), json!(branch_id));
                    }
                    ok(value)
                }
                Err(error) => bad(error),
            }
        }),
        ("POST", ["api", "sessions", id, "undo"]) => body_or_error!(request, |body| {
            let RewindRequest { force, plan, .. } = match RewindRequest::parse(&body) {
                Ok(request) => request,
                Err(error) => return Some(bad(error)),
            };
            match host.undo_files(id, force, plan).await {
                Ok((message, files, overwritten)) => {
                    let state = ui_state(host, id).await.unwrap_or(Value::Null);
                    publish_event(info, id, json!({"type": "state", "state": state}));
                    ok(json!({
                        "conversation": false,
                        "files": files,
                        "overwritten": overwritten,
                        "message": message,
                        "state": state,
                    }))
                }
                Err(error) => bad(error),
            }
        }),
        ("POST", ["api", "sessions", id, "put-back"]) => match host.put_back_files(id).await {
            Ok(files) => {
                let state = ui_state(host, id).await.unwrap_or(Value::Null);
                ok(
                    json!({"files": files, "message": "Put the last overwritten changes back.", "state": state}),
                )
            }
            Err(error) => bad(error),
        },
        ("POST", ["api", "sessions", id, "revert-files"]) => body_or_error!(request, |body| {
            let Ok(paths) = serde_json::from_value::<Vec<String>>(body["paths"].clone()) else {
                return Some(bad("Choose valid file paths."));
            };
            match host.revert_files(id, &paths).await {
                Ok(result) => ok(result),
                Err(error) => bad(error),
            }
        }),
        ("POST", ["api", "sessions", id, "suggestion"]) => body_or_error!(request, |body| {
            let turn = body["turn"].as_str();
            let result = if body["cancel"].as_bool() == Some(true) {
                host.dismiss_suggestion(id, turn).await
            } else {
                host.suggestion(id, turn).await
            };
            match result {
                Ok(result) => ok(result),
                Err(error) => bad(error),
            }
        }),
        ("POST", ["api", "sessions", id, "config"]) => body_or_error!(request, |body| {
            let key = body["key"].as_str().unwrap_or("");
            let value = body.get("value").cloned().unwrap_or(Value::Null);
            if matches!(key, "progress_updates" | "next_question") {
                let Some(enabled) = value.as_bool() else {
                    return Some(bad("expected a boolean setting"));
                };
                let saved = if key == "progress_updates" {
                    host.set_progress_updates(id, enabled).await
                } else {
                    host.set_next_question(id, enabled).await
                };
                return Some(match saved {
                    Ok(()) => ok(json!({"state": ui_state(host, id).await.unwrap_or(Value::Null)})),
                    Err(error) => bad(error),
                });
            }
            let validation = match key {
                "model" => match value.as_str().filter(|value| !value.trim().is_empty()) {
                    Some(_) => Ok(()),
                    None => Err("model must be a nonempty string"),
                },
                "reasoning" | "reasoning_effort" => match value.as_str() {
                    Some("low" | "medium" | "high") => Ok(()),
                    _ => Err("reasoning effort must be low, medium or high"),
                },
                "provider" => match ProviderKind::parse(value.as_str().unwrap_or("")) {
                    Some(_) => Ok(()),
                    None => Err("unknown provider"),
                },
                "api_base" | "api_key_env" => Ok(()),
                _ => Err("that setting cannot be changed on a session"),
            };
            match validation {
                Err(message) => bad(message),
                Ok(()) => {
                    let snapshot = value.clone();
                    let key = key.to_owned();
                    match host
                        .update_session_config(id, move |config| match key.as_str() {
                            "model" => {
                                if let Some(model) = snapshot.as_str() {
                                    config.model = model.trim().to_owned();
                                }
                            }
                            "reasoning" | "reasoning_effort" => {
                                if let Some(reasoning) = snapshot.as_str() {
                                    config.reasoning = reasoning.to_owned();
                                }
                            }
                            "provider" => {
                                if let Some(provider) =
                                    ProviderKind::parse(snapshot.as_str().unwrap_or(""))
                                {
                                    config.provider = provider;
                                    config.model = provider.default_model().to_owned();
                                }
                            }
                            "api_base" => {
                                config.api_base = snapshot
                                    .as_str()
                                    .map(str::trim)
                                    .filter(|value| !value.is_empty())
                                    .map(str::to_owned);
                            }
                            "api_key_env" => {
                                config.api_key_env = snapshot
                                    .as_str()
                                    .map(str::trim)
                                    .filter(|value| !value.is_empty())
                                    .map(str::to_owned);
                            }
                            _ => {}
                        })
                        .await
                    {
                        Ok(_) => {
                            let state = ui_state(host, id).await.unwrap_or(Value::Null);
                            ok(json!({"state": state}))
                        }
                        Err(error) => bad(error),
                    }
                }
            }
        }),
        ("POST", ["api", "sessions", id, "fork"]) => match host.fork_session(id).await {
            Ok(view) => ok(serde_json::to_value(view).unwrap_or_default()),
            Err(error) => bad(error),
        },
        ("GET", ["api", "sessions", id, "models"]) => match host.session_config(id).await {
            Ok(config) => ok(ui_models_reply(host, &config)),
            Err(error) => not_found(error),
        },
        ("GET", ["api", "sessions", id, "files"]) => match host.session(id).await {
            Ok(view) => ok(ws_files_for(
                &view.meta.cwd,
                &query_param(query, "q").unwrap_or_default(),
            )),
            Err(error) => not_found(error),
        },
        ("GET", ["api", "sessions", id, "image"]) => match host.session(id).await {
            Ok(view) => match resolve_linked(
                Path::new(&view.meta.cwd),
                &query_param(query, "path").unwrap_or_default(),
            ) {
                Ok(path) => image_response(&path),
                Err(error) => bad(error),
            },
            Err(error) => not_found(error),
        },
        ("GET", ["api", "sessions", id, "file"]) => match query_param(query, "path") {
            Some(relative) => match host.session(id).await {
                Ok(view) => match read_workspace_file(Path::new(&view.meta.cwd), &relative) {
                    Ok(file) => ok(file),
                    Err(error) => bad(error),
                },
                Err(error) => not_found(error),
            },
            None => bad("path is required"),
        },
        ("GET", ["api", "sessions", id, "file-info"]) => match query_param(query, "path") {
            Some(relative) => match host.session(id).await {
                Ok(view) => match resolve_linked(Path::new(&view.meta.cwd), &relative) {
                    Ok(path) => ok(file_info_json(&path, &relative)),
                    Err(error) => bad(error),
                },
                Err(error) => not_found(error),
            },
            None => bad("path is required"),
        },
        ("GET", ["api", "sessions", id, "file-preview"]) => match query_param(query, "path") {
            Some(relative) => match host.session(id).await {
                Ok(view) => match resolve_linked(Path::new(&view.meta.cwd), &relative) {
                    Ok(path) => match ui_file_preview_json(&path, &relative) {
                        Ok(preview) => ok(preview),
                        Err(error) => bad(error),
                    },
                    Err(error) => bad(error),
                },
                Err(error) => not_found(error),
            },
            None => bad("path is required"),
        },
        ("GET", ["api", "sessions", id, "pdf"]) => match query_param(query, "path") {
            Some(relative) => match host.session(id).await {
                Ok(view) => match resolve_linked(Path::new(&view.meta.cwd), &relative) {
                    Ok(path) => match read_capped(&path, 30_000_000) {
                        Ok(bytes) if bytes.len() <= 30_000_000 && bytes.starts_with(b"%PDF") => {
                            response(
                                "200 OK",
                                "application/pdf",
                                &[
                                    ("Content-Disposition", "inline"),
                                    ("Content-Security-Policy", "sandbox; frame-ancestors 'self'"),
                                    ("Cache-Control", "no-store"),
                                ],
                                &bytes,
                            )
                        }
                        Ok(_) => fail("415 Unsupported Media Type", "Not a PDF."),
                        Err(error) => bad(error),
                    },
                    Err(error) => bad(error),
                },
                Err(error) => not_found(error),
            },
            None => bad("path is required"),
        },
        ("POST", ["api", "sessions", id, "file-action"]) => {
            body_or_error!(request, |body| match host.session(id).await {
                Ok(view) => {
                    let relative = body["path"].as_str().unwrap_or("");
                    let action = body["action"].as_str().unwrap_or("");
                    match resolve_linked(Path::new(&view.meta.cwd), relative) {
                        Ok(path) => {
                            let launched = if action == "browser" {
                                let is_html = path
                                    .extension()
                                    .and_then(|ext| ext.to_str())
                                    .is_some_and(|ext| {
                                        matches!(ext.to_ascii_lowercase().as_str(), "html" | "htm")
                                    });
                                if !is_html {
                                    Err("Only HTML files can be opened in the browser preview."
                                        .to_owned())
                                } else if let Some(url) = preview_url(&path) {
                                    let program = if cfg!(target_os = "macos") {
                                        "open"
                                    } else {
                                        "xdg-open"
                                    };
                                    Command::new(program)
                                        .arg(&url)
                                        .stdin(Stdio::null())
                                        .stdout(Stdio::null())
                                        .stderr(Stdio::null())
                                        .spawn()
                                        .map(|_| ())
                                        .map_err(|error| error.to_string())
                                } else {
                                    Err("The HTML preview could not be started.".to_owned())
                                }
                            } else {
                                let editor = body["editor"].as_str().unwrap_or("code");
                                let line = body["line"].as_u64().unwrap_or(1);
                                launch_file_action(&path, action, editor, line)
                            };
                            match launched {
                                Ok(()) => ok(json!({"ok": true})),
                                Err(error) => bad(error),
                            }
                        }
                        Err(error) => bad(error),
                    }
                }
                Err(error) => not_found(error),
            })
        }
        ("GET", ["api", "sessions", id, "download"]) => match query_param(query, "path") {
            Some(relative) => match host.session(id).await {
                Ok(view) => match resolve_linked(Path::new(&view.meta.cwd), &relative) {
                    Ok(path) => {
                        let meta = std::fs::metadata(&path).map_err(|error| error.to_string());
                        match meta {
                            Ok(meta) if meta.len() > DOWNLOAD_MAX => fail(
                                "413 Payload Too Large",
                                "This file is too large to download here.",
                            ),
                            Ok(_) => match std::fs::read(&path) {
                                Ok(bytes) => {
                                    let name = path
                                        .file_name()
                                        .map(|name| name.to_string_lossy().into_owned())
                                        .unwrap_or_else(|| "download".to_owned());
                                    let safe: String = name
                                        .chars()
                                        .filter(|ch| *ch != '"' && *ch != '\n' && *ch != '\r')
                                        .collect();
                                    response(
                                        "200 OK",
                                        "application/octet-stream",
                                        &[
                                            (
                                                "Content-Disposition",
                                                &format!("attachment; filename=\"{safe}\""),
                                            ),
                                            (
                                                "Content-Security-Policy",
                                                "sandbox; default-src 'none'",
                                            ),
                                            ("Cache-Control", "no-store"),
                                        ],
                                        &bytes,
                                    )
                                }
                                Err(error) => bad(error.to_string()),
                            },
                            Err(error) => bad(error),
                        }
                    }
                    Err(error) => bad(error),
                },
                Err(error) => not_found(error),
            },
            None => bad("path is required"),
        },
        ("GET", ["api", "sessions", id, "export"]) => match host.session(id).await {
            Ok(view) => {
                let markdown = query_param(query, "format").as_deref() == Some("md");
                let (body, kind, ext) = if markdown {
                    (export_markdown(&view), "text/markdown; charset=utf-8", "md")
                } else {
                    (export_html(&view), "text/html; charset=utf-8", "html")
                };
                let filename = format!("jeeves-{}.{ext}", safe_filename(&view.meta.title));
                response(
                    "200 OK",
                    kind,
                    &[
                        (
                            "Content-Disposition",
                            &format!("attachment; filename=\"{filename}\""),
                        ),
                        ("Content-Security-Policy", "sandbox"),
                        ("Cache-Control", "no-store"),
                    ],
                    body.as_bytes(),
                )
            }
            Err(error) => not_found(error),
        },
        ("GET", ["api", "sessions", id, "diff"]) => match host.diff_session(id).await {
            Ok(diff) => ok(json!({"diff": diff})),
            Err(error) => bad(error),
        },
        ("GET", ["api", "sessions", id, "skills"]) => match host.session(id).await {
            Ok(view) => {
                let items = project_skills(Path::new(&view.meta.cwd));
                ok(json!({"items": items}))
            }
            Err(error) => not_found(error),
        },
        ("GET", ["api", "sessions", id, "csv"]) => match query_param(query, "path") {
            Some(relative) => match host.session(id).await {
                Ok(view) => match resolve_linked(Path::new(&view.meta.cwd), &relative) {
                    Ok(path) => csv_preview_json(&path, &relative),
                    Err(error) => bad(error),
                },
                Err(error) => not_found(error),
            },
            None => bad("path is required"),
        },
        ("GET", ["api", "sessions", id, "git"]) => {
            let operation = query_param(query, "op").unwrap_or_else(|| "status".to_owned());
            match host.session(id).await {
                Ok(view) => {
                    let cwd = PathBuf::from(&view.meta.cwd);
                    match operation.as_str() {
                        "status" | "diff" | "stat" | "branches" | "log" | "remotes"
                        | "worktrees" => {
                            let args: Vec<&str> = match operation.as_str() {
                                "status" => vec!["status", "--short", "--branch"],
                                "diff" => vec!["diff", "--no-color"],
                                "stat" => vec!["diff", "--stat"],
                                "branches" => vec!["branch", "--list", "--no-color"],
                                "remotes" => vec!["remote", "-v"],
                                "worktrees" => vec!["worktree", "list"],
                                _ => vec!["log", "-8", "--oneline", "--no-color"],
                            };
                            match git_command(&cwd, &args) {
                                Ok(output) => ok(json!({"git": true, "output": output})),
                                Err(error) => ok(json!({"git": false, "output": error})),
                            }
                        }
                        other => bad(format!("unknown git op {other}")),
                    }
                }
                Err(error) => not_found(error),
            }
        }
        ("POST", ["api", "sessions", id, "git"]) => {
            body_or_error!(request, |body| match host.session(id).await {
                Ok(view) => {
                    let cwd = PathBuf::from(&view.meta.cwd);
                    match git_workflow(host, &cwd, &body).await {
                        Ok(result) => ok(result),
                        Err(error) => bad(error),
                    }
                }
                Err(error) => not_found(error),
            })
        }
        ("POST", ["api", "sessions", id, action @ ("shell" | "verify")]) => {
            body_or_error!(request, |body| {
                let command = body["command"].as_str().unwrap_or("");
                let share = body["share"].as_bool().unwrap_or(true);
                let result = if *action == "verify" {
                    match body["revision"].as_str() {
                        Some(revision) => host.verify(id, revision, command).await,
                        None => Err("Missing turn revision.".into()),
                    }
                } else {
                    host.run_shell_command(id, command, share).await
                };
                match result {
                    Ok(result) => {
                        let mut event = result.clone();
                        if let Some(map) = event.as_object_mut() {
                            map.insert("type".to_owned(), json!("shell"));
                        }
                        publish_event(info, id, event);
                        let state = ui_state(host, id).await.unwrap_or(Value::Null);
                        publish_event(info, id, json!({"type": "idle", "state": state}));
                        ok(result)
                    }
                    Err(error) => {
                        let status = if error.contains("no session") || error.contains("not found")
                        {
                            "404 Not Found"
                        } else {
                            "400 Bad Request"
                        };
                        fail(status, error)
                    }
                }
            })
        }
        ("POST", ["api", "sessions", id, "terminal"]) => body_or_error!(request, |body| {
            let command = body["command"].as_str().unwrap_or("").trim().to_owned();
            if command.is_empty() {
                bad("command is required")
            } else {
                match host.run_shell_command(id, &command, false).await {
                    Ok(result) => ok(result),
                    Err(error) => bad(error),
                }
            }
        }),
        ("POST", ["api", "sessions", id, "terminal", "start"]) => match host.session(id).await {
            Ok(view) if view.meta.shell == ShellMode::Isolated => {
                bad("Interactive terminals are disabled for isolated sessions.")
            }
            Ok(view) => {
                let cwd = PathBuf::from(&view.meta.cwd);
                let terminal_log = host
                    .general_dir()
                    .join("terminals")
                    .join(format!("{}.log", safe_filename(id)));
                match start_terminal(&cwd, id, None, 30, 100, Some(terminal_log)) {
                    Ok(terminal) => ok(json!({"id": terminal})),
                    Err(error) => bad(error),
                }
            }
            Err(error) => not_found(error),
        },
        ("POST", ["api", "sessions", _id, "terminal", "input"]) => {
            body_or_error!(request, |body| {
                let terminal_id = body["id"].as_str().unwrap_or("");
                let data = body["data"].as_str().unwrap_or("");
                let terminal = terminals()
                    .lock()
                    .ok()
                    .and_then(|map| map.get(terminal_id).cloned());
                match terminal {
                    Some(terminal) => match terminal.lock() {
                        Ok(mut terminal) => match terminal.write_input(data.as_bytes()) {
                            Ok(()) => ok(json!({"ok": true})),
                            Err(error) => bad(error.to_string()),
                        },
                        Err(_) => server_error("terminal busy"),
                    },
                    None => not_found("terminal not found"),
                }
            })
        }
        ("GET", ["api", "sessions", id, "terminal", "history"]) => match host.session(id).await {
            Ok(_) => {
                let path = host
                    .general_dir()
                    .join("terminals")
                    .join(format!("{}.log", safe_filename(id)));
                let bytes = std::fs::read(&path).unwrap_or_default();
                let start = bytes.len().saturating_sub(512 * 1024);
                ok(json!({
                    "output": String::from_utf8_lossy(&bytes[start..]),
                    "bytes": bytes.len(),
                    "truncated": start > 0,
                }))
            }
            Err(error) => not_found(error),
        },
        ("GET", ["api", "sessions", _id, "terminal", "output"]) => {
            let terminal_id = query_param(query, "id").unwrap_or_default();
            let after: usize = query_param(query, "after")
                .and_then(|value| value.parse().ok())
                .unwrap_or(0);
            let terminal = terminals()
                .lock()
                .ok()
                .and_then(|map| map.get(&terminal_id).cloned());
            match terminal {
                Some(terminal) => match terminal.lock() {
                    Ok(terminal) => {
                        let data = terminal
                            .output
                            .lock()
                            .map(|data| data.clone())
                            .unwrap_or_default();
                        let start = after.min(data.len());
                        let text = String::from_utf8_lossy(&data[start..]).into_owned();
                        ok(
                            json!({"output": text, "next": data.len(), "exited": terminal.exited.load(Ordering::Relaxed)}),
                        )
                    }
                    Err(_) => server_error("terminal busy"),
                },
                None => not_found("terminal not found"),
            }
        }
        ("POST", ["api", "sessions", _id, "terminal", "close"]) => {
            body_or_error!(request, |body| {
                let terminal_id = body["id"].as_str().unwrap_or("");
                let removed = terminals()
                    .lock()
                    .ok()
                    .and_then(|mut map| map.remove(terminal_id));
                if let Some(terminal) = removed
                    && let Ok(mut terminal) = terminal.lock()
                {
                    let _ = terminal.child.kill();
                    let _ = terminal.child.wait();
                }
                ok(json!({"ok": true}))
            })
        }
        ("GET", ["api", "mcp"]) => match host.mcp_list() {
            Ok(servers) => {
                let items: Vec<Value> = servers
                    .into_iter()
                    .map(|(name, server)| json!({"name": name, "server": server}))
                    .collect();
                ok(json!({"servers": items}))
            }
            Err(error) => server_error(error),
        },
        ("POST", ["api", "mcp"]) => match json_body(request) {
            Ok(mut body) => {
                if let Some(line) = body["command_line"].as_str() {
                    let parts = split_command_line(line);
                    if let Some((command, args)) = parts.split_first() {
                        body["command"] = json!(command);
                        body["args"] = json!(args);
                    }
                }
                if let Some(line) = body["pairs_line"].as_str() {
                    let mut env = serde_json::Map::new();
                    for pair in split_command_line(line) {
                        if let Some((key, value)) = pair.split_once('=') {
                            env.insert(key.to_owned(), json!(value));
                        }
                    }
                    body["env"] = Value::Object(env);
                }
                let action = body["action"].as_str().unwrap_or("");
                let name = body["name"].as_str().unwrap_or("").trim();
                match action {
                    "add" => {
                        let mut server = crate::McpServer::default();
                        if let Some(url) = body["url"]
                            .as_str()
                            .filter(|value| !value.trim().is_empty())
                        {
                            server.url = Some(url.trim().to_owned());
                        }
                        if let Some(command) = body["command"]
                            .as_str()
                            .filter(|value| !value.trim().is_empty())
                        {
                            server.command = Some(command.trim().to_owned());
                            server.args = body["args"]
                                .as_array()
                                .map(|items| {
                                    items
                                        .iter()
                                        .filter_map(|item| item.as_str().map(str::to_owned))
                                        .collect()
                                })
                                .unwrap_or_default();
                        }
                        if server.url.is_none() && server.command.is_none() {
                            bad("url or command is required")
                        } else {
                            for (key, value) in body["env"].as_object().into_iter().flatten() {
                                if let Some(value) = value.as_str() {
                                    server.env.insert(key.clone(), value.to_owned());
                                }
                            }
                            for (key, value) in body["headers"].as_object().into_iter().flatten() {
                                if let Some(value) = value.as_str() {
                                    server.headers.insert(key.clone(), value.to_owned());
                                }
                            }
                            match host.mcp_add(name, server) {
                                Ok(()) => ok(json!({"ok": true})),
                                Err(error) => bad(error),
                            }
                        }
                    }
                    "remove" => match host.mcp_remove(name) {
                        Ok(removed) => ok(json!({"ok": removed})),
                        Err(error) => bad(error),
                    },
                    other => bad(format!("unknown mcp action {other}")),
                }
            }
            Err(error) => bad(error),
        },
        ("GET", ["api", "mcp", name, "tools"]) => match host.mcp_tools(name, None).await {
            Ok(result) => ok(result),
            Err(error) => bad(error),
        },
        ("POST", ["api", "mcp", name, "call"]) => body_or_error!(request, |body| {
            let tool = body["tool"].as_str().unwrap_or("").trim();
            if tool.is_empty() {
                bad("tool is required")
            } else {
                let parsed = match body.get("arguments") {
                    None | Some(Value::Null) => Ok(json!({})),
                    Some(Value::String(text)) if text.trim().is_empty() => Ok(json!({})),
                    Some(Value::String(text)) => serde_json::from_str::<Value>(text.trim())
                        .map_err(|error| format!("Arguments must be valid JSON: {error}")),
                    Some(value) => Ok(value.clone()),
                };
                match parsed {
                    Ok(arguments) if arguments.is_object() => {
                        match host.mcp_call(name, tool, arguments).await {
                            Ok(result) => ok(result),
                            Err(error) => fail("502 Bad Gateway", error),
                        }
                    }
                    Ok(_) => bad("Arguments must be a JSON object."),
                    Err(error) => bad(error),
                }
            }
        }),
        ("GET", ["api", "workbench", "git"]) => {
            let folder = match ui_workbench_folder(
                host,
                query_param(query, "session"),
                query_param(query, "folder").or_else(|| query_param(query, "cwd")),
            )
            .await
            {
                Ok(folder) => folder,
                Err(error) => return Some(conflict(error)),
            };
            let limit = query_param(query, "limit")
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(100)
                .clamp(1, 500);
            match git_status_payload_limit(&folder, limit) {
                Ok(value) => ok(value),
                Err(error) => ok(
                    json!({"git": false, "error": error, "branch": "", "files": [], "worktrees": [], "upstream": "", "ahead": 0, "behind": 0}),
                ),
            }
        }
        ("GET", ["api", "workbench", "git-summary"]) => {
            let folder = match ui_workbench_folder(
                host,
                query_param(query, "session"),
                query_param(query, "folder").or_else(|| query_param(query, "cwd")),
            )
            .await
            {
                Ok(folder) => folder,
                Err(error) => return Some(conflict(error)),
            };
            match git_summary_payload(&folder) {
                Ok(value) => ok(value),
                Err(error) => ok(
                    json!({"git": false, "error": error, "root": folder.to_string_lossy(), "branch": "", "changes": 0, "dirty": false, "worktrees": [], "gh": false, "web": null}),
                ),
            }
        }
        ("GET", ["api", "workbench", "git-diff"]) => {
            let folder = match ui_workbench_folder(
                host,
                query_param(query, "session"),
                query_param(query, "folder").or_else(|| query_param(query, "cwd")),
            )
            .await
            {
                Ok(folder) => folder,
                Err(error) => return Some(conflict(error)),
            };
            let relative = query_param(query, "path").unwrap_or_default();
            let staged = query_param(query, "staged").as_deref() == Some("1");
            let untracked = query_param(query, "untracked").as_deref() == Some("1");
            match git_diff_payload(&folder, &relative, staged, untracked) {
                Ok(value) => ok(value),
                Err(error) => bad(error),
            }
        }
        ("GET", ["api", "workbench", "git-commit"]) => {
            let folder = match ui_workbench_folder(
                host,
                query_param(query, "session"),
                query_param(query, "folder").or_else(|| query_param(query, "cwd")),
            )
            .await
            {
                Ok(folder) => folder,
                Err(error) => return Some(conflict(error)),
            };
            let revision = query_param(query, "commit").unwrap_or_default();
            match git_commit_payload(&folder, &revision) {
                Ok(value) => ok(value),
                Err(error) => bad(error),
            }
        }
        ("GET", ["api", "workbench", "state"]) => ok(json!({
            "values": crate::workbench::state::read_workbench_state(host.general_dir()),
            "trash": host.trash_list(),
            "home": host.home().to_string_lossy(),
            "version": env!("CARGO_PKG_VERSION"),
            "busy": host.any_busy(),
        })),
        ("GET", ["api", "workbench", "trash"]) => {
            let items: Vec<Value> = host
                .trash_list()
                .into_iter()
                .map(|mut item| {
                    let updated = item["deleted_at"].as_u64().unwrap_or(0) / 1000;
                    item["updated"] = json!(updated);
                    item
                })
                .collect();
            ok(json!({"items": items}))
        }
        ("GET", ["api", "workbench", "model-metadata"]) => {
            let model = query_param(query, "model").unwrap_or_default();
            if model.len() > 500 {
                bad("Invalid model ID.")
            } else {
                ok(json!({"model": model, "metadata": GeneralHost::model_metadata(&model)}))
            }
        }
        ("GET", ["api", "workbench", "advanced"]) => ok(advanced_view(host)),
        ("GET", ["api", "workbench", "accounts"]) => ok(host.accounts_overview()),
        ("POST", ["api", "workbench", "account"]) => body_or_error!(request, |body| {
            let service = body["service"].as_str().unwrap_or("").trim();
            let id = body["id"].as_str().unwrap_or("").trim();
            let action = body["action"].as_str().unwrap_or("switch");
            let result = match action {
                "switch" => host.switch_account(service, id),
                "remove" => host.remove_pool_account(service, id),
                other => Err(format!("unknown account action {other}")),
            };
            match result {
                Ok(_) => ok(host.accounts_overview()),
                Err(error) => bad(error),
            }
        }),
        ("GET", ["api", "workbench", "connections"]) => {
            host.refresh_chatgpt_status().await;
            ok(connections_overview(host))
        }
        ("GET", ["api", "workbench", "skills"]) => {
            let mut items = Vec::new();
            for (name, file) in host.global_skill_paths() {
                if file.metadata().is_ok_and(|meta| meta.len() <= 1_000_000)
                    && let Ok(text) = std::fs::read_to_string(&file)
                {
                    items.push(json!({"name": name, "text": text, "path": file}));
                }
            }
            ok(json!({"items": items}))
        }
        ("GET", ["api", "workbench", "scripts"]) => {
            let cwd = match query_param(query, "session").filter(|value| !value.is_empty()) {
                Some(session) => host
                    .session_meta(&session)
                    .ok()
                    .flatten()
                    .map(|meta| canonical_path_string(&session_project_path(&meta)))
                    .unwrap_or_default(),
                None => canonical_path_string(
                    &query_param(query, "folder")
                        .or_else(|| query_param(query, "cwd"))
                        .unwrap_or_default(),
                ),
            };
            let items = host.project_scripts(&cwd);
            ok(json!({"items": items, "project": cwd}))
        }
        ("GET", ["api", "workbench", "usage"]) => {
            let sessions = host.list_sessions().await.unwrap_or_default();
            let rows: Vec<Value> = sessions
                .into_iter()
                .map(|meta| {
                    let row = ui_row(host, &meta);
                    let config = host.config();
                    json!({
                        "id": meta.id,
                        "title": meta.title,
                        "cwd": meta.cwd,
                        "model": meta.model,
                        "provider": meta.provider,
                        "updated_at": meta.updated_at,
                        "updated": meta.updated_at / 1000,
                        "asked": meta.updated_at / 1000,
                        "project": row["project"].clone(),
                        "branch": row["branch"].clone(),
                        "pinned": meta.pinned,
                        "archived": meta.archived,
                        "busy": host.is_busy(&meta.id),
                        "cost": meta.cost_usd,
                        "cost_known": meta.cost_known,
                        "input": meta.input_tokens,
                        "cached": meta.cached_tokens,
                        "output": meta.output_tokens,
                        "calls": meta.model_calls,
                        "service": service_label(&config),
                        "plan": false,
                        "status": "",
                        "seen": 0,
                        "summary": "",
                    })
                })
                .collect();
            ok(json!({
                "items": rows,
                "note": "Local session estimates, not a provider bill or remaining subscription quota.",
            }))
        }
        ("GET", ["api", "workbench", "csv"]) => {
            let session = query_param(query, "session").unwrap_or_default();
            let relative = query_param(query, "path").unwrap_or_default();
            match host.session(&session).await {
                Ok(view) => match resolve_linked(Path::new(&view.meta.cwd), &relative) {
                    Ok(path) => csv_preview_json(&path, &relative),
                    Err(error) => bad(error),
                },
                Err(error) => not_found(error),
            }
        }
        ("GET", ["api", "workbench", "health"]) => {
            let config_error = host.config_problem();
            let disk_free = disk_free_bytes(host.home());
            let ui_bytes = std::fs::metadata(crate::workbench::state::workbench_state_path(
                host.general_dir(),
            ))
            .map(|meta| meta.len())
            .unwrap_or(0);
            let terminal_count = terminals().lock().map(|map| map.len()).unwrap_or(0);
            let git_available = find_program("git").is_some();
            ok(json!({
                "ok": config_error.is_none(),
                "version": env!("CARGO_PKG_VERSION"),
                "pid": std::process::id(),
                "started": info.started,
                "busy": host.any_busy(),
                "build": env!("CARGO_PKG_VERSION"),
                "home": host.home().to_string_lossy(),
                "git": git_available,
                "disk_free": disk_free,
                "ui_bytes": ui_bytes,
                "terminals": terminal_count,
                "config_ok": config_error.is_none(),
                "config_error": config_error,
            }))
        }
        ("GET", ["api", "workbench", "files"]) => {
            if let Some(session) = query_param(query, "session").filter(|value| !value.is_empty()) {
                let path = query_param(query, "path").unwrap_or_default();
                let session_root = query_param(query, "root").as_deref() == Some("session");
                match workbench_files_browse(host, &session, &path, session_root).await {
                    Ok(value) => ok(value),
                    Err(error) => bad(error),
                }
            } else {
                let folder = query_param(query, "folder")
                    .or_else(|| query_param(query, "cwd"))
                    .unwrap_or_default();
                let path = query_param(query, "path").unwrap_or_default();
                match ui_folder_browse(&folder, &path) {
                    Ok(value) => ok(value),
                    Err(error) => bad(error),
                }
            }
        }
        ("GET", ["api", "workbench", "limits"]) => {
            let fresh = query_param(query, "fresh").as_deref() == Some("1");
            let mut items = Vec::new();
            match limits_read("chatgpt", fresh).await {
                Ok(mut value) => {
                    if let Some(object) = value.as_object_mut() {
                        object.insert("id".to_owned(), json!("chatgpt"));
                        object.insert("name".to_owned(), json!("ChatGPT"));
                    }
                    items.push(value);
                }
                Err(error) => {
                    items.push(json!({"id": "chatgpt", "name": "ChatGPT", "state": "error", "detail": error}));
                }
            }
            ok(json!({"items": items}))
        }
        ("GET", ["api", "workbench", "workspaces"]) => ok(workspaces_overview(host).await),
        ("GET", ["api", "workbench", "terminals"]) => {
            let session_filter = query_param(query, "session").filter(|value| !value.is_empty());
            let after: usize = query_param(query, "after")
                .and_then(|value| value.parse().ok())
                .unwrap_or(0);
            let items: Vec<Value> = terminals()
                .lock()
                .map(|map| {
                    map.iter()
                        .filter_map(|(id, terminal)| {
                            let terminal = terminal.lock().ok()?;
                            if session_filter
                                .as_deref()
                                .is_some_and(|wanted| terminal.owner != wanted)
                            {
                                return None;
                            }
                            let data = terminal
                                .output
                                .lock()
                                .map(|data| data.clone())
                                .unwrap_or_default();
                            let start = after.min(data.len());
                            let exited = terminal.exited.load(Ordering::Relaxed);
                            Some(json!({
                                "id": id,
                                "owner": terminal.owner,
                                "name": terminal.name,
                                "cwd": terminal.cwd,
                                "exited": exited,
                                "exit": if exited { Some(0) } else { None },
                                "cursor": data.len(),
                                "output": String::from_utf8_lossy(&data[start..]),
                                "next": data.len(),
                                "rows": terminal.rows,
                                "cols": terminal.cols,
                                "reset": false,
                            }))
                        })
                        .collect()
                })
                .unwrap_or_default();
            ok(json!({"items": items, "terminals": items}))
        }
        ("POST", ["api", "workbench", "endpoint-key"]) => body_or_error!(request, |body| {
            let name = body["name"].as_str().unwrap_or("").trim();
            let valid_name = !name.is_empty()
                && name.len() <= 101
                && name
                    .chars()
                    .next()
                    .is_some_and(|ch| ch.is_ascii_uppercase() || ch == '_')
                && name
                    .chars()
                    .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_');
            if !valid_name {
                bad("Use an uppercase environment-variable name, such as CUSTOM_API_KEY.")
            } else if body.get("key").is_none() || body["key"].is_null() {
                match host.remove_key(name) {
                    Ok(_) => ok(json!({"ok": true})),
                    Err(error) => bad(error.to_string()),
                }
            } else {
                match body["key"].as_str().map(str::trim) {
                    Some(key) if !key.is_empty() && key.len() <= 20_000 => {
                        match host.save_key(name, key) {
                            Ok(()) => ok(json!({"ok": true})),
                            Err(error) => bad(error.to_string()),
                        }
                    }
                    _ => bad("Invalid API key."),
                }
            }
        }),
        ("POST", ["api", "workbench", "repair-config"]) => body_or_error!(request, |body| {
            if body["confirm"].as_bool() != Some(true) {
                bad("Confirm resetting the invalid configuration.")
            } else {
                match host.repair_config() {
                    Ok(backup) => ok(json!({"backup": backup.to_string_lossy()})),
                    Err(error) => bad(error),
                }
            }
        }),
        ("POST", ["api", "workbench", "restore"]) => body_or_error!(request, |body| {
            let id = body["id"].as_str().unwrap_or("");
            match host.restore_session(id).await {
                Ok(view) => {
                    let restored_id = view.meta.id.clone();
                    let mut value = serde_json::to_value(view).unwrap_or_default();
                    if let Some(map) = value.as_object_mut() {
                        map.insert("id".to_owned(), json!(restored_id));
                    }
                    ok(value)
                }
                Err(error) => bad(error),
            }
        }),
        ("POST", ["api", "workbench", "purge"]) => body_or_error!(request, |body| {
            if body["trash"].as_bool() == Some(true) {
                match host.empty_trash() {
                    Ok(removed) => ok(json!({"ok": true, "removed": removed})),
                    Err(error) => server_error(error),
                }
            } else {
                let id = body["id"].as_str().unwrap_or("");
                if body["confirm"].as_str() != Some(id) {
                    return Some(bad("Confirm the trashed conversation before deleting it."));
                }
                match host.purge_trashed_session(id) {
                    Ok(()) => ok(json!({"ok": true})),
                    Err(error) => bad(error),
                }
            }
        }),
        ("POST", ["api", "workbench", "state"]) => body_or_error!(request, |body| {
            let changes = body.get("changes").cloned().unwrap_or_else(|| json!({}));
            let client = body["client"].as_str().unwrap_or("");
            let seq = body["seq"].as_u64().unwrap_or(0);
            match crate::workbench::state::patch_workbench_state(
                host.general_dir(),
                &changes,
                client,
                seq,
            ) {
                Ok(values) => ok(json!({"values": values})),
                Err(error) => bad(error),
            }
        }),
        ("POST", ["api", "workbench", "advanced"]) => {
            body_or_error!(request, |body| match apply_advanced(host, &body) {
                Ok(view) => ok(view),
                Err(error) => bad(error),
            })
        }
        ("POST", ["api", "workbench", "connection-models"]) => body_or_error!(request, |body| {
            let id = body["id"].as_str().unwrap_or("");
            let config = if id.is_empty() || id == "current" {
                host.config()
            } else {
                match connection_by_id(host, id) {
                    Some(config) => config,
                    None => return Some(bad("Connection not found.")),
                }
            };
            let mut reply = ui_models_reply(host, &config);
            let mut metadata = serde_json::Map::new();
            if let Some(models) = reply["models"].as_array() {
                for model in models.iter().filter_map(Value::as_str) {
                    metadata.insert(model.to_owned(), GeneralHost::model_metadata(model));
                }
            }
            reply["metadata"] = Value::Object(metadata);
            ok(reply)
        }),
        ("POST", ["api", "workbench", "connection"]) => {
            body_or_error!(request, |body| match handle_connection_post(host, &body) {
                Ok(result) => {
                    let mut overview = connections_overview(host);
                    if let Value::Object(target) = &mut overview
                        && let Value::Object(extra) = result
                    {
                        for (key, value) in extra {
                            target.entry(key).or_insert(value);
                        }
                    }
                    ok(overview)
                }
                Err(error) => bad(error),
            })
        }
        ("POST", ["api", "workbench", "skill"]) => body_or_error!(request, |body| {
            let name = body["name"].as_str().unwrap_or("");
            let valid_name = !name.is_empty()
                && name.len() <= 80
                && name
                    .chars()
                    .next()
                    .is_some_and(|ch| ch.is_ascii_alphanumeric())
                && name
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'));
            if !valid_name {
                bad("Use letters, numbers, dots, underscores or dashes for the skill name.")
            } else {
                let root = host.home().join("skills");
                let _ = std::fs::create_dir_all(&root);
                let folder = root.join(name);
                let target = folder.join("SKILL.md");
                if root.is_symlink() || folder.is_symlink() || target.is_symlink() {
                    bad("A linked skill cannot be edited here.")
                } else if body["remove"].as_bool() == Some(true) {
                    if body["confirm"].as_bool() != Some(true) {
                        bad("Confirm removal.")
                    } else {
                        match std::fs::remove_file(&target) {
                            Ok(()) => {
                                let _ = std::fs::remove_dir(&folder);
                                ok(json!({"ok": true}))
                            }
                            Err(error) => bad(error.to_string()),
                        }
                    }
                } else {
                    let text = body["text"].as_str().unwrap_or("");
                    if text.is_empty() || text.len() > 1_000_000 {
                        bad("Skill text is empty or too large.")
                    } else if target.exists() && body["replace"].as_bool() != Some(true) {
                        conflict("This skill exists. Confirm replacement.")
                    } else {
                        let result = std::fs::create_dir_all(&folder).and_then(|_| {
                            let temp = folder.join(".SKILL.md.tmp");
                            std::fs::write(&temp, text)?;
                            std::fs::rename(temp, &target)
                        });
                        match result {
                            Ok(()) => ok(json!({"ok": true})),
                            Err(error) => bad(error.to_string()),
                        }
                    }
                }
            }
        }),
        ("POST", ["api", "workbench", "scripts"]) => body_or_error!(request, |body| {
            let session = body["session"].as_str().unwrap_or("");
            let cwd = if !session.is_empty() {
                match host.session(session).await {
                    Ok(view) => canonical_path_string(&session_project_path(&view.meta)),
                    Err(error) => {
                        return Some(not_found(error));
                    }
                }
            } else {
                canonical_path_string(
                    body["cwd"]
                        .as_str()
                        .or_else(|| body["folder"].as_str())
                        .unwrap_or(""),
                )
            };
            if cwd.is_empty() {
                bad("cwd or session is required")
            } else {
                if !body["items"].is_null() {
                    let raw = body["items"].as_array().cloned().unwrap_or_default();
                    if raw.len() > 30 {
                        bad("Too many scripts (maximum 30).")
                    } else {
                        let mut items = Vec::new();
                        let mut problem = None;
                        for item in raw {
                            let name = item["name"].as_str().unwrap_or("").trim();
                            let command = item["command"].as_str().unwrap_or("").trim();
                            if name.is_empty()
                                || name.chars().count() > 60
                                || command.is_empty()
                                || command.chars().count() > 4000
                                || command.contains('\n')
                            {
                                problem = Some(
                                    "Each script needs a name (up to 60 characters) and one command line (up to 4000 characters).",
                                );
                                break;
                            }
                            items.push(json!({
                                "name": name,
                                "command": command,
                                "setup": item["setup"].as_bool() == Some(true),
                            }));
                        }
                        match problem {
                            Some(message) => bad(message),
                            None => match host.save_project_scripts(&cwd, Some(items)) {
                                Ok(items) => ok(json!({"items": items, "project": cwd})),
                                Err(error) => server_error(error),
                            },
                        }
                    }
                } else {
                    let items = host.project_scripts(&cwd);
                    ok(json!({"items": items, "project": cwd}))
                }
            }
        }),
        ("POST", ["api", "workbench", "limits-install"]) => body_or_error!(request, |body| {
            let service = body["service"].as_str().unwrap_or("");
            if body["confirm"].as_bool() != Some(true) {
                bad("Confirm the installation first.")
            } else {
                match limits_install(service).await {
                    Ok(result) => ok(result),
                    Err(error) => bad(error),
                }
            }
        }),
        ("POST", ["api", "workbench", "cleanup"]) => body_or_error!(request, |body| {
            let id = body["id"].as_str().unwrap_or("");
            if id.is_empty() || id.len() > 120 || body["confirm"].as_str() != Some(id) {
                bad("Type the workspace ID to confirm removal.")
            } else {
                match host.cleanup_workspace(id) {
                    Ok(path) => ok(json!({"ok": true, "retired_path": path})),
                    Err(e) if e.kind() == std::io::ErrorKind::ResourceBusy => {
                        conflict(e.to_string())
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        not_found("workspace not found")
                    }
                    Err(e) => bad(e.to_string()),
                }
            }
        }),
        ("POST", ["api", "workbench", "promote"]) => body_or_error!(request, |body| {
            let session = body["session"].as_str().unwrap_or("");
            let raw_destination = body["destination"].as_str().unwrap_or("").trim();
            let destination = if let Some(rest) = raw_destination.strip_prefix("~/") {
                PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(rest)
            } else {
                PathBuf::from(raw_destination)
            };
            let move_it = body["move"].as_bool() == Some(true);
            match host.session(session).await {
                Err(error) => not_found(error),
                Ok(view) => {
                    let source = PathBuf::from(&view.meta.cwd);
                    let Ok(source) = source.canonicalize() else {
                        return Some(bad("The workspace folder is missing."));
                    };
                    let workspaces_root = host.general_dir().join("workspaces").canonicalize();
                    if !workspaces_root.is_ok_and(|root| source.parent() == Some(&root)) {
                        bad("Only private workspace conversations can be promoted.")
                    } else if !destination.is_absolute() {
                        bad("Choose an absolute destination path.")
                    } else if destination.exists() {
                        conflict(
                            "The destination already exists. Choose a new name; nothing was overwritten.",
                        )
                    } else if destination.parent().is_none_or(|parent| !parent.is_dir()) {
                        bad("The destination's parent folder does not exist.")
                    } else if destination == source || destination.starts_with(&source) {
                        bad("Choose a destination outside the source.")
                    } else if move_it && host.is_busy(session) {
                        conflict("Wait until the model is done before moving the workspace.")
                    } else if move_it && body["confirm"].as_bool() != Some(true) {
                        bad("Confirm moving the files; the old conversation stays in place.")
                    } else {
                        if move_it {
                            match host.promote_workspace(session, &destination).await {
                                Ok(()) => ok(
                                    json!({"path": destination, "needs_trust": true, "original_kept": false, "moved": true}),
                                ),
                                Err(e) if e.kind() == std::io::ErrorKind::ResourceBusy => {
                                    conflict(e.to_string())
                                }
                                Err(e) => bad(e.to_string()),
                            }
                        } else {
                            match copy_recursive(&source, &destination) {
                                Ok(_) => ok(
                                    json!({"path": destination, "needs_trust": true, "original_kept": true, "moved": false}),
                                ),
                                Err(e) => bad(e),
                            }
                        }
                    }
                }
            }
        }),
        ("POST", ["api", "workbench", "terminal"]) => body_or_error!(request, |body| {
            let action = body["action"].as_str().unwrap_or("");
            match action {
                "start" => {
                    let session = body["session"].as_str().unwrap_or("");
                    match host.session(session).await {
                        Ok(view) if view.meta.shell == ShellMode::Isolated => {
                            bad("Interactive terminals are disabled for isolated sessions.")
                        }
                        Ok(view) => {
                            let count = terminals().lock().map(|map| map.len()).unwrap_or(0);
                            if count >= 12 {
                                conflict("Close a terminal before opening another (maximum 12).")
                            } else {
                                let cwd = PathBuf::from(&view.meta.cwd);
                                let name = body["name"].as_str();
                                let terminal_log = host
                                    .general_dir()
                                    .join("terminals")
                                    .join(format!("{}.log", safe_filename(session)));
                                match start_terminal(
                                    &cwd,
                                    session,
                                    name,
                                    body["rows"].as_u64().unwrap_or(30) as u16,
                                    body["cols"].as_u64().unwrap_or(100) as u16,
                                    Some(terminal_log),
                                ) {
                                    Ok(id) => {
                                        if let Some(command) = body["command"]
                                            .as_str()
                                            .filter(|value| !value.trim().is_empty())
                                        {
                                            let terminal = terminals()
                                                .lock()
                                                .ok()
                                                .and_then(|map| map.get(&id).cloned());
                                            if let Some(terminal) = terminal
                                                && let Ok(mut terminal) = terminal.lock()
                                            {
                                                let _ = terminal.write_input(
                                                    format!("{}\r", command.trim()).as_bytes(),
                                                );
                                            }
                                        }
                                        ok(json!({
                                            "id": id,
                                            "owner": session,
                                            "name": body["name"].as_str().unwrap_or("Terminal"),
                                            "cwd": cwd.to_string_lossy(),
                                            "rows": body["rows"].as_u64().unwrap_or(30),
                                            "cols": body["cols"].as_u64().unwrap_or(100),
                                            "exited": false,
                                            "exit": null,
                                            "cursor": 0,
                                            "output": "",
                                        }))
                                    }
                                    Err(error) => bad(error),
                                }
                            }
                        }
                        Err(error) => not_found(error),
                    }
                }
                "input" => {
                    let terminal_id = body["id"].as_str().unwrap_or("");
                    let text = body["text"].as_str().unwrap_or("");
                    let terminal = terminals()
                        .lock()
                        .ok()
                        .and_then(|map| map.get(terminal_id).cloned());
                    match terminal {
                        Some(terminal) => match terminal.lock() {
                            Ok(mut terminal) => match terminal.write_input(text.as_bytes()) {
                                Ok(()) => ok(json!({"ok": true})),
                                Err(error) => bad(error.to_string()),
                            },
                            Err(_) => server_error("terminal busy"),
                        },
                        None => not_found("No such terminal."),
                    }
                }
                "resize" => {
                    let terminal_id = body["id"].as_str().unwrap_or("");
                    let rows = body["rows"].as_u64().unwrap_or(30) as u16;
                    let cols = body["cols"].as_u64().unwrap_or(100) as u16;
                    let terminal = terminals()
                        .lock()
                        .ok()
                        .and_then(|map| map.get(terminal_id).cloned());
                    match terminal {
                        Some(terminal) => match terminal.lock() {
                            Ok(mut terminal) => match terminal.resize(rows, cols) {
                                Ok(()) => ok(
                                    json!({"ok": true, "rows": terminal.rows, "cols": terminal.cols}),
                                ),
                                Err(error) => bad(error),
                            },
                            Err(_) => server_error("terminal busy"),
                        },
                        None => not_found("No such terminal."),
                    }
                }
                "close" => {
                    let terminal_id = body["id"].as_str().unwrap_or("");
                    let removed = terminals()
                        .lock()
                        .ok()
                        .and_then(|mut map| map.remove(terminal_id));
                    if let Some(terminal) = removed
                        && let Ok(mut terminal) = terminal.lock()
                    {
                        let _ = terminal.child.kill();
                        let _ = terminal.child.wait();
                    }
                    ok(json!({"ok": true}))
                }
                other => bad(format!("unknown terminal action {other}")),
            }
        }),
        ("POST", ["api", "workbench", "open-folder"]) => body_or_error!(request, |body| {
            let raw = if let Some(session) = body["session"].as_str() {
                host.session(session)
                    .await
                    .map(|view| view.meta.cwd)
                    .unwrap_or_default()
            } else {
                body["folder"].as_str().unwrap_or("").to_owned()
            };
            match std::fs::canonicalize(&raw) {
                Ok(path) if path.is_dir() => {
                    let program = if cfg!(target_os = "macos") {
                        "open"
                    } else {
                        "xdg-open"
                    };
                    match Command::new(program)
                        .arg(&path)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn()
                    {
                        Ok(_) => ok(json!({"ok": true})),
                        Err(error) => bad(error.to_string()),
                    }
                }
                _ => bad("That folder does not exist."),
            }
        }),
        ("POST", ["api", "workbench", "editor"]) => body_or_error!(request, |body| {
            let editor = body["editor"].as_str().unwrap_or("code");
            let session = body["session"].as_str().unwrap_or("");
            if !matches!(editor, "code" | "cursor" | "windsurf" | "zed") {
                bad("Choose a supported editor.")
            } else {
                match host.session(session).await {
                    Ok(view) => {
                        let cwd = PathBuf::from(&view.meta.cwd);
                        let relative = body["path"].as_str().unwrap_or(".");
                        let target = cwd.canonicalize().and_then(|root| {
                            let target = root.join(relative).canonicalize()?;
                            if !target.starts_with(&root) {
                                return Err(std::io::Error::new(
                                    std::io::ErrorKind::PermissionDenied,
                                    "outside workspace",
                                ));
                            }
                            Ok(target)
                        });
                        match target {
                            Ok(target) => {
                                let line = body["line"].as_u64().unwrap_or(1).max(1);
                                let mut command = Command::new(editor);
                                if target.is_file() && editor != "zed" {
                                    command
                                        .arg("--goto")
                                        .arg(format!("{}:{line}", target.to_string_lossy()));
                                } else {
                                    command.arg(&target);
                                }
                                match command
                                    .stdin(Stdio::null())
                                    .stdout(Stdio::null())
                                    .stderr(Stdio::null())
                                    .spawn()
                                {
                                    Ok(_) => ok(json!({"ok": true})),
                                    Err(error) => bad(format!("Could not start {editor}: {error}")),
                                }
                            }
                            Err(error) => bad(format!("That path could not be opened: {error}")),
                        }
                    }
                    Err(error) => not_found(error),
                }
            }
        }),
        ("POST", ["api", "workbench", "save-as"]) => body_or_error!(request, |body| {
            let session = body["session"].as_str().unwrap_or("");
            let relative = body["path"].as_str().unwrap_or(".");
            let raw_destination = body["destination"].as_str().unwrap_or("").trim();
            let destination = if let Some(rest) = raw_destination.strip_prefix("~/") {
                let home = std::env::var("HOME").unwrap_or_default();
                PathBuf::from(home).join(rest)
            } else {
                PathBuf::from(raw_destination)
            };
            if !destination.is_absolute() {
                bad("Choose an absolute destination path.")
            } else {
                match host.session(session).await {
                    Ok(view) => {
                        let cwd = PathBuf::from(&view.meta.cwd);
                        let source = if relative.trim().is_empty() || relative == "." {
                            cwd.canonicalize().map_err(|error| error.to_string())
                        } else {
                            resolve_linked(&cwd, relative)
                        };
                        match source {
                            Ok(source) => {
                                if destination.exists() {
                                    conflict(
                                        "The destination already exists. Choose a new name; nothing was overwritten.",
                                    )
                                } else if destination.parent().is_none_or(|parent| !parent.is_dir())
                                {
                                    bad("The destination's parent folder does not exist.")
                                } else if destination == source
                                    || destination.starts_with(&source)
                                    || source.starts_with(&destination)
                                {
                                    bad("Choose a destination outside the source.")
                                } else {
                                    match copy_recursive(&source, &destination) {
                                        Ok(()) => {
                                            ok(json!({"path": destination.to_string_lossy()}))
                                        }
                                        Err(error) => bad(error),
                                    }
                                }
                            }
                            Err(error) => bad(error),
                        }
                    }
                    Err(error) => not_found(error),
                }
            }
        }),
        ("POST", ["api", "workbench", "git"]) => body_or_error!(request, |body| {
            let session = body["session"].as_str().unwrap_or("");
            match host.session(session).await {
                Ok(view) => {
                    let cwd = PathBuf::from(&view.meta.cwd);
                    match git_workflow(host, &cwd, &body).await {
                        Ok(result) => ok(result),
                        Err(error) => bad(error),
                    }
                }
                Err(error) => not_found(error),
            }
        }),
        ("POST", ["api", "shutdown"]) => {
            if host.any_busy() {
                conflict("Something is running here.")
            } else {
                info.shutdown.store(true, Ordering::SeqCst);
                info.shutdown_notify.notify_one();
                ok(json!({"ok": true}))
            }
        }
        ("POST", ["api", "sessions", id, "message"]) => {
            let body = match json_body(request) {
                Ok(body) => body,
                Err(error) => return Some(bad(error)),
            };
            let text = body["text"].as_str().unwrap_or("").to_owned();
            let mode = body["mode"].as_str().unwrap_or("steer");
            if !matches!(mode, "steer" | "queue") {
                return Some(bad("Message mode must be steer or queue."));
            }
            let mut images: Vec<String> = Vec::new();
            if let Some(list) = body["images"].as_array() {
                if list.len() > 8 {
                    return Some(bad("at most 8 images can be attached to one message"));
                }
                for item in list {
                    if let Some(data) = item["data"].as_str() {
                        let name = item["name"].as_str().unwrap_or("image.png").to_lowercase();
                        if data.starts_with("data:") {
                            images.push(data.to_owned());
                        } else {
                            let mime = if name.ends_with(".jpg") || name.ends_with(".jpeg") {
                                "image/jpeg"
                            } else if name.ends_with(".gif") {
                                "image/gif"
                            } else if name.ends_with(".webp") {
                                "image/webp"
                            } else {
                                "image/png"
                            };
                            images.push(format!("data:{mime};base64,{data}"));
                        }
                    } else if let Some(value) = item.as_str() {
                        images.push(value.to_owned());
                    }
                }
            }
            if text.trim().is_empty() && images.is_empty() {
                return Some(bad("message is empty"));
            }
            let image_count = images.len();
            if host.is_busy(id) {
                if images.is_empty() && !text.trim().is_empty() {
                    let queued = host.enqueue_while_busy(id, &text, mode == "queue");
                    if queued {
                        publish_event(
                            info,
                            id,
                            json!({"type":"queue_changed", "queued_messages":ui_queue(host,id)}),
                        );
                        ok(json!({"result": "queued"}))
                    } else {
                        bad("could not queue message")
                    }
                } else {
                    conflict(
                        "This session is busy; image messages wait until the current turn finishes.",
                    )
                }
            } else {
                if body["while_busy"] == true {
                    return Some(conflict("The turn finished. Your draft has not been sent."));
                }
                let next_n = match host.session_extras(id).await {
                    Ok(extras) => extras["next_turn"].as_u64().unwrap_or(0),
                    Err(error) => return Some(not_found(error)),
                };
                spawn_ui_turn(
                    host.clone(),
                    Arc::clone(info),
                    (*id).to_owned(),
                    text,
                    images,
                    next_n,
                    image_count,
                );
                ok(json!({"result": "started"}))
            }
        }
        ("POST", ["api", "sessions", id, "messages"]) => {
            let body = match json_body(request) {
                Ok(body) => body,
                Err(error) => {
                    write_all(stream, &bad(error)).await;
                    return None;
                }
            };
            let text = body["text"].as_str().unwrap_or("").to_owned();
            let mode = body["mode"].as_str().unwrap_or("steer");
            if !matches!(mode, "steer" | "queue") {
                write_all(stream, &bad("Message mode must be steer or queue.")).await;
                return None;
            }
            let images: Vec<String> = body["images"]
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| {
                            item.as_str()
                                .or_else(|| item["data"].as_str())
                                .map(str::to_owned)
                        })
                        .collect()
                })
                .unwrap_or_default();
            if host.is_busy(id) {
                if images.is_empty() && !text.trim().is_empty() {
                    if mode == "queue" {
                        host.enqueue_pending(id, &text);
                    } else {
                        host.enqueue_message(id, &text);
                    }
                    publish_event(
                        info,
                        id,
                        json!({"type": "queue", "queued": host.queued_messages(id)}),
                    );
                    write_all(
                        stream,
                        &reply(
                            "202 Accepted",
                            json!({"queued": true, "mode": mode, "text": text}),
                        ),
                    )
                    .await;
                } else if images.is_empty() {
                    write_all(stream, &bad("message is empty")).await;
                } else {
                    write_all(
                        stream,
                        &conflict("This session is busy; image messages wait until the current turn finishes."),
                    )
                    .await;
                }
                return None;
            }
            let header = b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n";
            write_all(stream, header).await;
            let (tx, mut rx) = tokio::sync::mpsc::channel::<GeneralEvent>(64);
            let host_clone = host.clone();
            let id_owned = (*id).to_owned();
            let task = tokio::spawn(async move {
                let mut next_text = text;
                let mut next_images = images;
                loop {
                    let emitter_tx = tx.clone();
                    let emitter = Arc::new(move |event: GeneralEvent| {
                        crate::workbench::forward_event(&emitter_tx, event);
                    });
                    let result = host_clone
                        .send_message_with_images(&id_owned, &next_text, next_images, emitter)
                        .await;
                    let cancelled = matches!(&result, Ok(turn) if turn.status == "cancelled");
                    let next = if result.is_ok() && !cancelled {
                        host_clone.take_pending(&id_owned)
                    } else {
                        None
                    };
                    if let Some(text) = next {
                        next_text = text;
                        next_images = Vec::new();
                        continue;
                    }
                    return result;
                }
            });
            let mut connected = true;
            while let Some(event) = rx.recv().await {
                if let Ok(mut value) = serde_json::to_value(&event) {
                    let seq = info
                        .events
                        .lock()
                        .map(|mut hub| hub.publish(id, &value))
                        .unwrap_or(0);
                    if let Value::Object(map) = &mut value {
                        map.insert("seq".to_owned(), json!(seq));
                        map.insert("session".to_owned(), json!(id));
                    }
                    let event_name = match &event {
                        GeneralEvent::User { .. } => "user",
                        GeneralEvent::StreamReset => "stream_reset",
                        GeneralEvent::TextDelta { .. } => "text_delta",
                        GeneralEvent::ReasoningDelta { .. } => "reasoning_delta",
                        GeneralEvent::ToolStart { .. } => "tool_start",
                        GeneralEvent::ToolOutput { .. } => "tool_output",
                        GeneralEvent::ToolEnd { .. } => "tool_end",
                        GeneralEvent::TurnDone { .. } => "turn_done",
                        GeneralEvent::Error { .. } => "error",
                    };
                    let data = serde_json::to_string(&value).unwrap_or_default();
                    let packet = format!("event: {event_name}\nid: {seq}\ndata: {data}\n\n");
                    if connected {
                        connected = matches!(
                            tokio::time::timeout(
                                Duration::from_secs(5),
                                stream.write_all(packet.as_bytes())
                            )
                            .await,
                            Ok(Ok(()))
                        );
                    }
                }
            }
            let failure = match task.await {
                Ok(Ok(_)) => None,
                Ok(Err(error)) => Some(error),
                Err(e) => Some(format!("Turn stopped: {e}")),
            };
            if let Some(error) = failure {
                let data = json!({"type": "error", "message": error});
                publish_event(info, id, data.clone());
                let packet = format!("event: error\ndata: {data}\n\n");
                write_all(stream, packet.as_bytes()).await;
            }
            return None;
        }
        _ => not_found("not found"),
    };
    Some(response)
}

fn server_state_path(general_dir: &Path) -> PathBuf {
    general_dir.join("web-server.json")
}

// This registration is intentionally removed on shutdown. A durable Store would
// treat its absence on the next launch as data loss. Reuse its lock only.
fn lock_server_state(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let lock = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(nix::libc::O_NOFOLLOW)
        .open(path.with_added_extension("lock"))?;
    lock.lock()?;
    Ok(lock)
}

fn write_server_state(
    general_dir: &Path,
    url: &str,
    port: u16,
    pid: u32,
    started: u64,
) -> std::io::Result<()> {
    std::fs::create_dir_all(general_dir)?;
    let path = server_state_path(general_dir);
    let _lock = lock_server_state(&path)?;
    let value = json!({
        "url": url,
        "port": port,
        "pid": pid,
        "version": env!("CARGO_PKG_VERSION"),
        "started": started,
    });
    // The launch URL contains a bearer token. Replace even an older public file atomically.
    let mut tmp = tempfile::NamedTempFile::new_in(general_dir)?;
    serde_json::to_writer(tmp.as_file_mut(), &value)?;
    tmp.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn clear_server_state(general_dir: &Path, pid: u32) {
    let path = server_state_path(general_dir);
    if let Ok(_lock) = lock_server_state(&path)
        && let Ok(text) = std::fs::read_to_string(&path)
        && let Ok(value) = serde_json::from_str::<Value>(&text)
        && value["pid"].as_u64() == Some(u64::from(pid))
    {
        let _ = std::fs::remove_file(path);
    }
}

fn ping_server(port: u16, token: &str) -> bool {
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) = StdTcpStream::connect_timeout(&address, Duration::from_millis(800)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(1500)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(1500)));
    let request = format!(
        "GET /api/ping HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
    );
    if stream.write_all(request.as_bytes()).is_err() {
        return false;
    }
    let mut response = String::new();
    let _ = stream.read_to_string(&mut response);
    response.starts_with("HTTP/1.1 200") || response.starts_with("HTTP/1.0 200")
}

fn spawn_background(general_dir: &Path, port: u16, subcommand: Option<&str>) -> Result<(), String> {
    if let Ok(text) = std::fs::read_to_string(server_state_path(general_dir))
        && let Ok(state) = serde_json::from_str::<Value>(&text)
    {
        let state_port = state["port"].as_u64().unwrap_or(0) as u16;
        let url = state["url"].as_str().unwrap_or("");
        let token = url.split("?token=").nth(1).unwrap_or("");
        if state_port != 0
            && (port == 0 || port == state_port)
            && !token.is_empty()
            && ping_server(state_port, token)
        {
            println!(
                "{}",
                json!({
                    "url": url,
                    "port": state_port,
                    "version": env!("CARGO_PKG_VERSION"),
                    "pid": state["pid"],
                    "reused": true,
                    "stale": false,
                })
            );
            let _ = std::io::stdout().flush();
            return Ok(());
        }
    }
    let exe = std::env::current_exe()
        .map_err(|error| format!("could not find the executable: {error}"))?;
    let mut command = Command::new(exe);
    command
        .args(subcommand)
        .args([
            "--daemon",
            "--json",
            "--no-open",
            "--port",
            &port.to_string(),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|error| format!("could not start the background server: {error}"))?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or("background server stdout unavailable")?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or("background server stderr unavailable")?;
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        let read = stdout.read(&mut byte).map_err(|error| error.to_string())?;
        if read == 0 || byte[0] == b'\n' {
            break;
        }
        line.push(byte[0]);
        if line.len() > 8192 {
            break;
        }
    }
    let text = String::from_utf8_lossy(&line).trim().to_owned();
    if text.is_empty() {
        let status = child.wait().map_err(|error| error.to_string())?;
        let mut error = String::new();
        let _ = stderr.read_to_string(&mut error);
        return Err(if error.trim().is_empty() {
            format!("background server exited with {status}")
        } else {
            error.trim().to_owned()
        });
    }
    println!("{text}");
    let _ = std::io::stdout().flush();
    Ok(())
}

/// `subcommand` is the executable's server entry, if one is needed when
/// reinvoking it as a background process.
pub async fn serve(
    host: &GeneralHost,
    args: &[String],
    subcommand: Option<&str>,
) -> Result<i32, String> {
    let mut port: u16 = 0;
    let mut no_open = false;
    let mut json_out = false;
    let mut background = false;
    let mut daemon = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--port" => {
                index += 1;
                port = args
                    .get(index)
                    .ok_or_else(|| "--port needs a value".to_owned())?
                    .parse()
                    .map_err(|_| "--port must be a number".to_owned())?;
            }
            "--no-open" => no_open = true,
            "--json" => json_out = true,
            "--background" => background = true,
            "--daemon" => daemon = true,
            other => return Err(format!("unknown web option {other}")),
        }
        index += 1;
    }
    if background && !daemon {
        return spawn_background(host.general_dir(), port, subcommand).map(|_| 0);
    }
    let listener = TcpListener::bind(("127.0.0.1", port))
        .await
        .map_err(|error| format!("could not bind web server: {error}"))?;
    let address = listener.local_addr().map_err(|error| error.to_string())?;
    let token = random_token();
    let url = format!("http://127.0.0.1:{}/?token={}", address.port(), token);
    let started = now_secs();
    write_server_state(
        host.general_dir(),
        &url,
        address.port(),
        std::process::id(),
        started,
    )
    .map_err(|error| format!("could not register local web server: {error}"))?;
    if json_out {
        println!(
            "{}",
            json!({"url": url, "port": address.port(), "version": env!("CARGO_PKG_VERSION"), "pid": std::process::id()})
        );
    } else {
        println!("Jeeves web: {url}\nLocal only, signed in by that address. Ctrl-C stops it.");
        if !no_open {
            crate::host::open_browser(&url);
        }
    }
    let _ = std::io::stdout().flush();
    let info = Arc::new(ServerInfo {
        token,
        port: address.port(),
        started,
        tickets: Mutex::new(HashMap::new()),
        signins: Mutex::default(),
        shutdown: AtomicBool::new(false),
        shutdown_notify: tokio::sync::Notify::new(),
        events: Mutex::new(EventHub::default()),
    });
    let _wake = {
        let host = host.clone();
        let info = info.clone();
        tokio::spawn(async move {
            let mut last_error = None;
            while !info.shutdown.load(Ordering::SeqCst) {
                let local = host.clone();
                let error = match tokio::task::spawn_blocking(move || local.wake_followups()).await
                {
                    Ok(Ok(_)) => None,
                    Ok(Err(e)) => Some(e.to_string()),
                    Err(e) => Some(e.to_string()),
                };
                if error != last_error
                    && let Some(message) = &error
                {
                    eprintln!("Follow-up checks paused: {message}");
                }
                last_error = error;
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        })
    };
    let _responses = {
        let host = host.clone();
        let info = info.clone();
        tokio::spawn(async move {
            let mut last_error = None;
            while !info.shutdown.load(Ordering::SeqCst) {
                let error = host.process_followups().await.err().map(|e| e.to_string());
                if error != last_error
                    && let Some(message) = &error
                {
                    eprintln!("Follow-up actions paused: {message}");
                }
                last_error = error;
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        })
    };
    loop {
        if info.shutdown.load(Ordering::SeqCst) {
            break;
        }
        tokio::select! {
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, _)) => {
                        let host = host.clone();
                        let info = info.clone();
                        tokio::spawn(async move { handle(host, info, stream).await; });
                    }
                    Err(_) => continue,
                }
            }
            _ = tokio::signal::ctrl_c() => break,
            _ = info.shutdown_notify.notified() => {
                if info.shutdown.load(Ordering::SeqCst) {
                    break;
                }
            }
        }
    }
    {
        _wake.abort();
        _responses.abort();
    }
    clear_server_state(host.general_dir(), std::process::id());
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_cursor_replays_only_unpublished_turns_even_after_the_stream_buffer_wraps() {
        let mut hub = EventHub::default();
        hub.publish("session", &json!({"type":"user", "n":0}));
        let done = hub.publish("session", &json!({"type":"turn_end"}));
        let active = hub.publish("session", &json!({"type":"user", "n":1}));
        let next = hub.publish("session", &json!({"type":"tool_start"}));
        assert_eq!(hub.history_cursor("session", 1), done);
        let (cursor, gap, replay, _) = hub.subscribe("session", Some(done));
        assert_eq!(cursor, next);
        assert!(!gap);
        assert_eq!(
            replay.iter().map(|(seq, _)| *seq).collect::<Vec<_>>(),
            [active, next]
        );

        for _ in 0..1000 {
            hub.publish("session", &json!({"type":"tool_output", "delta":"line"}));
        }
        let (cursor, gap, replay, _) =
            hub.subscribe("session", Some(hub.history_cursor("session", 1)));
        assert!(gap);
        assert_eq!(replay.first().unwrap().0, active);
        assert_eq!(replay.last().unwrap().0, cursor);
        assert_eq!(hub.history_cursor("session", 2), cursor);
        let rewound = hub.publish("session", &json!({"type":"history"}));
        hub.publish("session", &json!({"type":"user", "n":0}));
        assert_eq!(hub.history_cursor("session", 0), rewound);
    }

    #[test]
    fn registration_survives_restarts_and_late_shutdown_of_an_older_server() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = server_state_path(dir.path());
        // A previous release left this marker after a normal shutdown.
        std::fs::write(path.with_added_extension("lock"), b"1").unwrap();
        write_server_state(dir.path(), "first", 4000, 1, 10).unwrap();
        clear_server_state(dir.path(), 1);
        assert!(!path.exists());
        write_server_state(dir.path(), "second", 4001, 2, 20).unwrap();
        clear_server_state(dir.path(), 1);
        let state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(state["pid"], 2);
        assert_eq!(state["url"], "second");
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        clear_server_state(dir.path(), 2);
        assert!(!path.exists());
    }

    #[test]
    fn change_summary_counts_content_only_inside_hunks() {
        let changes = ui_changes_payload(json!({
            "files": [{"path":"状态.txt"}, {"path":"preview.png"}],
            "patch": "diff --git a/状态.txt b/状态.txt\n--- a/状态.txt\n+++ b/状态.txt\n@@ -1 +1 @@\n--- old\n+++ new\ndiff --git a/preview.png b/preview.png\nBinary files differ\n"
        }));
        assert_eq!(changes["files"][0]["added"], 1);
        assert_eq!(changes["files"][0]["deleted"], 1);
        assert_eq!(changes["files"][1]["binary"], true);
    }

    #[test]
    fn command_line_splits_quotes() {
        assert_eq!(
            split_command_line(r#"npx -y "@modelcontextprotocol/server-everything" --x 'a b'"#),
            vec![
                "npx".to_owned(),
                "-y".to_owned(),
                "@modelcontextprotocol/server-everything".to_owned(),
                "--x".to_owned(),
                "a b".to_owned(),
            ]
        );
    }

    #[test]
    fn ticket_scopes_are_tight() {
        assert!(valid_ticket_scope("/api/sessions/abc-123/"));
        assert!(valid_ticket_scope("/api/workbench/bootstrap.js"));
        assert!(!valid_ticket_scope("/api/sessions/abc/../def/"));
        assert!(!valid_ticket_scope("/api/config"));
    }

    #[test]
    fn tokens_compare_exactly() {
        assert!(token_matches("abc", "abc"));
        assert!(!token_matches("abc", "abd"));
        assert!(!token_matches("ab", "abc"));
    }
}
