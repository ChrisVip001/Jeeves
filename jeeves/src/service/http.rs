//! HTTP framing, query/body parsing, and local ticket authentication helpers.
use super::ServerInfo;
use crate::codec::percent_decode;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

pub(super) const TICKET_TTL_S: u64 = 1800;

pub(super) fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

pub(super) fn response(
    status: &str,
    content_type: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> Vec<u8> {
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

pub(super) fn json_response(status: &str, value: &Value) -> Vec<u8> {
    let body = serde_json::to_vec(value).unwrap_or_default();
    response(
        status,
        "application/json; charset=utf-8",
        &[("Cache-Control", "no-store")],
        &body,
    )
}

pub(super) fn file_response(content_type: &str, body: &str) -> Vec<u8> {
    response(
        "200 OK",
        content_type,
        &[("Cache-Control", "no-cache")],
        body.as_bytes(),
    )
}

pub(super) fn reply(status: &str, value: Value) -> Vec<u8> {
    json_response(status, &value)
}

pub(super) fn ok(value: Value) -> Vec<u8> {
    reply("200 OK", value)
}

pub(super) fn fail(status: &str, error: impl ToString) -> Vec<u8> {
    reply(status, json!({"error": error.to_string()}))
}

pub(super) fn bad(error: impl ToString) -> Vec<u8> {
    fail("400 Bad Request", error)
}

pub(super) fn not_found(error: impl ToString) -> Vec<u8> {
    fail("404 Not Found", error)
}

pub(super) fn conflict(error: impl ToString) -> Vec<u8> {
    fail("409 Conflict", error)
}

pub(super) fn server_error(error: impl ToString) -> Vec<u8> {
    fail("500 Internal Server Error", error)
}

pub(super) fn text_response(status: &str, body: &str) -> Vec<u8> {
    response(
        status,
        "text/plain; charset=utf-8",
        &[("Cache-Control", "no-store")],
        body.as_bytes(),
    )
}

pub(super) struct Ticket {
    pub(super) scope: String,
    pub(super) expires: u64,
}

pub(super) fn random_token() -> String {
    crate::identity::random_token().expect("secure randomness is required for the local service")
}

pub(super) fn token_matches(candidate: &str, token: &str) -> bool {
    candidate.len() == token.len()
        && candidate
            .bytes()
            .zip(token.bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
}

pub(super) fn valid_ticket_scope(scope: &str) -> bool {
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

pub(super) fn issue_ticket(info: &ServerInfo, scope: &str) -> String {
    issue_ticket_with_held(info, scope, "")
}

pub(super) fn issue_ticket_with_held(info: &ServerInfo, scope: &str, held: &str) -> String {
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

pub(super) fn ticket_allows(info: &ServerInfo, ticket: &str, path: &str) -> bool {
    let Ok(tickets) = info.tickets.lock() else {
        return false;
    };
    let Some(entry) = tickets.get(ticket) else {
        return false;
    };
    entry.expires > now_secs() && path.starts_with(&entry.scope)
}

pub(super) struct Request {
    pub(super) method: String,
    pub(super) path: String,
    pub(super) headers: HashMap<String, String>,
    pub(super) body: Vec<u8>,
}

pub(super) async fn read_request(stream: &mut TcpStream) -> std::io::Result<Option<Request>> {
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

pub(super) fn json_body(request: &Request) -> Result<Value, String> {
    if request.body.is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_slice(&request.body).map_err(|error| format!("invalid JSON body: {error}"))
}

pub(super) async fn write_all(stream: &mut TcpStream, bytes: &[u8]) {
    let _ = stream.write_all(bytes).await;
    let _ = stream.flush().await;
}

pub(super) fn query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        if percent_decode(name) == key {
            return Some(percent_decode(value));
        }
    }
    None
}

pub(super) fn host_header_ok(request: &Request, info: &ServerInfo) -> bool {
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

pub(super) fn origin_ok(request: &Request, info: &ServerInfo) -> bool {
    let Some(origin) = request.headers.get("origin") else {
        return true;
    };
    let origin = origin.trim();
    let port = info.port;
    origin == format!("http://127.0.0.1:{port}") || origin == format!("http://localhost:{port}")
}

pub(super) fn request_allowed(
    request: &Request,
    info: &ServerInfo,
    path: &str,
    query: &str,
) -> bool {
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
