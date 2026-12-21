//! ACP v1 agent over stdio for `jeeves acp` (newline-delimited JSON-RPC).
//! Sessions load, prompts stream updates, and cancellation interrupts the host turn.
use jeeves::{GeneralEvent, GeneralHost, TranscriptEntry};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

type Output = Arc<tokio::sync::Mutex<tokio::io::BufWriter<tokio::io::Stdout>>>;

async fn send_message(out: &Output, value: Value) {
    let text = serde_json::to_string(&value).unwrap_or_default();
    let mut guard = out.lock().await;
    let _ = guard.write_all(format!("{text}\n").as_bytes()).await;
    let _ = guard.flush().await;
}

async fn send_result(out: &Output, id: Value, result: Value) {
    send_message(out, json!({"jsonrpc": "2.0", "id": id, "result": result})).await;
}

async fn send_error(out: &Output, id: Value, code: i64, message: &str) {
    send_message(
        out,
        json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}),
    )
    .await;
}

fn parse_prompt(blocks: Option<&Value>) -> Result<(String, Vec<String>), String> {
    let mut text = String::new();
    let mut images = Vec::new();
    for block in blocks.and_then(Value::as_array).into_iter().flatten() {
        match block["type"].as_str() {
            Some("text") => {
                if let Some(value) = block["text"].as_str() {
                    text.push_str(value);
                }
            }
            Some("image") => {
                let Some(data) = block["data"].as_str() else {
                    return Err("Invalid image block.".to_owned());
                };
                let mime = block["mimeType"].as_str().unwrap_or("image/png");
                images.push(format!("data:{mime};base64,{data}"));
            }
            Some("resource") => {
                let Some(resource) = block.get("resource") else {
                    continue;
                };
                let uri = resource["uri"].as_str().unwrap_or("");
                if let Some(value) = resource["text"].as_str() {
                    text.push_str(&format!("\n[resource {uri}]\n{value}\n"));
                } else if let Some(blob) = resource["blob"].as_str() {
                    let mime = resource["mimeType"]
                        .as_str()
                        .unwrap_or("application/octet-stream");
                    if mime.starts_with("image/") {
                        images.push(format!("data:{mime};base64,{blob}"));
                    } else {
                        text.push_str(&format!(
                            "\n[resource {uri} ({mime}, {} base64 bytes)]\n",
                            blob.len()
                        ));
                    }
                }
            }
            Some("resource_link") => {
                let uri = block["uri"].as_str().unwrap_or("");
                let name = block["name"].as_str().unwrap_or(uri);
                text.push_str(&format!("\n[resource {name}: {uri}]\n"));
            }
            _ => {}
        }
    }
    if text.trim().is_empty() && images.is_empty() {
        Err("The prompt has no supported content.".to_owned())
    } else {
        Ok((text.trim().to_owned(), images))
    }
}

fn parse_acp_mcp(params: &Value) -> Result<Vec<(String, jeeves::McpServer)>, String> {
    let Some(list) = params.get("mcpServers") else {
        return Ok(Vec::new());
    };
    let Some(items) = list.as_array() else {
        return Err("Invalid MCP configuration.".to_owned());
    };
    if items.len() > 32 {
        return Err("Too many MCP servers.".to_owned());
    }
    let mut servers = Vec::new();
    for item in items {
        let name = item["name"].as_str().unwrap_or("").trim();
        let valid = !name.is_empty()
            && name.len() <= 80
            && name
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_alphanumeric())
            && name
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'));
        if !valid {
            return Err("Invalid MCP server name.".to_owned());
        }
        let mut server = jeeves::McpServer::default();
        if let Some(url) = item["url"]
            .as_str()
            .filter(|url| url.starts_with("http://") || url.starts_with("https://"))
        {
            server.url = Some(url.to_owned());
            if let Some(headers) = item["headers"].as_object() {
                for (key, value) in headers {
                    if let Some(value) = value.as_str() {
                        server.headers.insert(key.clone(), value.to_owned());
                    }
                }
            }
        } else if let Some(command) = item["command"]
            .as_str()
            .filter(|command| !command.trim().is_empty())
        {
            server.command = Some(command.to_owned());
            server.args = item["args"]
                .as_array()
                .map(|args| {
                    args.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            if let Some(env) = item["env"].as_object() {
                for (key, value) in env {
                    if let Some(value) = value.as_str() {
                        server.env.insert(key.clone(), value.to_owned());
                    }
                }
            }
        } else {
            return Err("Invalid MCP server configuration.".to_owned());
        }
        servers.push((name.to_owned(), server));
    }
    Ok(servers)
}

async fn replay(out: &Output, session_id: &str, transcript: &[TranscriptEntry]) {
    for entry in transcript {
        let update = match entry {
            TranscriptEntry::Decision { text, .. } | TranscriptEntry::User { text } => json!({
                "sessionUpdate": "user_message_chunk",
                "content": {"type": "text", "text": text}
            }),
            TranscriptEntry::Assistant { text } => json!({
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": text}
            }),
            TranscriptEntry::Tool {
                id,
                command,
                status,
                output,
            } => json!({
                "sessionUpdate": "tool_call",
                "toolCallId": id,
                "title": command,
                "kind": "execute",
                "status": if status.starts_with("exit 0") { "completed" } else { "failed" },
                "rawInput": {"command": command},
                "rawOutput": output,
                "content": [{"type": "content", "content": {"type": "text", "text": output}}]
            }),
            TranscriptEntry::Compaction { note } => json!({
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": format!("\n[{note}]\n")}
            }),
            TranscriptEntry::Shell {
                command,
                output,
                rc,
                shared,
            } => json!({
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": format!("\n$ !{command} [rc {} · {}]\n{output}\n", rc.map_or_else(|| "signal".to_owned(), |code| code.to_string()), if *shared { "shared" } else { "local" })}
            }),
            TranscriptEntry::Error { .. } => continue,
        };
        send_message(
            out,
            json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {"sessionId": session_id, "update": update}
            }),
        )
        .await;
    }
}

pub async fn serve(host: GeneralHost) -> Result<i32, String> {
    let stdin = tokio::io::stdin();
    let mut lines = BufReader::new(stdin).lines();
    let out: Output = Arc::new(tokio::sync::Mutex::new(tokio::io::BufWriter::new(
        tokio::io::stdout(),
    )));
    let mut sessions: HashMap<String, Arc<AtomicBool>> = HashMap::new();
    let mut initialized = false;
    while let Some(line) = lines.next_line().await.map_err(|error| error.to_string())? {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let message: Value = match serde_json::from_str(line) {
            Ok(value) => value,
            Err(_) => {
                send_error(&out, Value::Null, -32700, "Parse error").await;
                continue;
            }
        };
        let valid = message.is_object()
            && message.get("jsonrpc").and_then(Value::as_str) == Some("2.0")
            && message.get("method").and_then(Value::as_str).is_some()
            && message
                .get("id")
                .is_none_or(|id| id.is_null() || id.is_string() || id.is_number());
        if !valid {
            send_error(&out, Value::Null, -32600, "Invalid request").await;
            continue;
        }
        let has_id = message.get("id").is_some();
        let id = message.get("id").cloned();
        let method = message["method"].as_str().unwrap_or("");
        let params = message.get("params").cloned().unwrap_or_else(|| json!({}));
        if !params.is_object() {
            if let Some(id) = id {
                send_error(&out, id, -32602, "params must be an object.").await;
            }
            continue;
        }
        if !initialized && method != "initialize" {
            if method == "session/cancel" {
                if let Some(sid) = params["sessionId"].as_str() {
                    host.interrupt(sid);
                }
                continue;
            }
            if let Some(id) = id {
                send_error(&out, id, -32600, "Initialize the connection first.").await;
            }
            continue;
        }
        match method {
            "initialize" => {
                if initialized {
                    if let Some(id) = id {
                        send_error(&out, id, -32600, "Already initialized.").await;
                    }
                    continue;
                }
                let protocol = params.get("protocolVersion").and_then(Value::as_i64);
                if protocol.is_none_or(|version| version < 1) {
                    if let Some(id) = id {
                        send_error(
                            &out,
                            id,
                            -32602,
                            "protocolVersion must be a positive integer.",
                        )
                        .await;
                    }
                    continue;
                }
                initialized = true;
                if let Some(id) = id {
                    send_result(
                        &out,
                        id,
                        json!({
                            "protocolVersion": 1,
                            "agentInfo": {
                                "name": "jeeves-general",
                                "version": env!("CARGO_PKG_VERSION")
                            },
                            "agentCapabilities": {
                                "loadSession": true,
                                "promptCapabilities": {"image": true, "embeddedContext": true},
                                "mcpCapabilities": {"http": true, "sse": false}
                            },
                            "authMethods": []
                        }),
                    )
                    .await;
                }
            }
            "session/new" | "session/load" => {
                let load = method == "session/load";
                let servers = match parse_acp_mcp(&params) {
                    Ok(servers) => servers,
                    Err(error) => {
                        if let Some(id) = id {
                            send_error(&out, id, -32602, &error).await;
                        }
                        continue;
                    }
                };
                if load {
                    let session_id = params["sessionId"].as_str().unwrap_or("").to_owned();
                    let valid_id = !session_id.is_empty()
                        && session_id.len() <= 200
                        && session_id
                            .chars()
                            .next()
                            .is_some_and(|ch| ch.is_ascii_alphanumeric())
                        && session_id
                            .chars()
                            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'));
                    if !valid_id {
                        if let Some(id) = id {
                            send_error(&out, id, -32602, "Invalid sessionId.").await;
                        }
                        continue;
                    }
                    let cwd = params["cwd"].as_str().unwrap_or("").to_owned();
                    let existing_active = sessions
                        .get(&session_id)
                        .map(|flag| flag.load(Ordering::SeqCst));
                    if existing_active == Some(true) {
                        if let Some(id) = id {
                            send_error(
                                &out,
                                id,
                                -32000,
                                "Cannot load a session while a prompt is running.",
                            )
                            .await;
                        }
                        continue;
                    }
                    let view = match host.session(&session_id).await {
                        Ok(view) => view,
                        Err(_) => {
                            if let Some(id) = id {
                                send_error(&out, id, -32602, "Session not found.").await;
                            }
                            continue;
                        }
                    };
                    if !cwd.is_empty()
                        && let (Ok(requested), Ok(stored)) = (
                            std::path::Path::new(&cwd).canonicalize(),
                            std::path::Path::new(&view.meta.cwd).canonicalize(),
                        )
                        && requested != stored
                    {
                        if let Some(id) = id {
                            send_error(
                                &out,
                                id,
                                -32602,
                                "cwd does not match the saved session directory.",
                            )
                            .await;
                        }
                        continue;
                    }
                    let mut mcp_failed = false;
                    for (name, server) in &servers {
                        if host.mcp_add(name, server.clone()).is_err() {
                            mcp_failed = true;
                            break;
                        }
                    }
                    if mcp_failed {
                        if let Some(id) = id {
                            send_error(&out, id, -32602, "Invalid session or MCP configuration.")
                                .await;
                        }
                        continue;
                    }
                    sessions.insert(session_id.clone(), Arc::new(AtomicBool::new(false)));
                    replay(&out, &session_id, &view.transcript).await;
                    if let Some(id) = id {
                        send_result(&out, id, json!({})).await;
                    }
                } else {
                    let cwd = params["cwd"].as_str().unwrap_or("");
                    let dir = std::path::Path::new(cwd);
                    if cwd.is_empty() || !dir.is_absolute() || !dir.is_dir() {
                        if let Some(id) = id {
                            send_error(
                                &out,
                                id,
                                -32602,
                                "cwd must be an existing absolute directory.",
                            )
                            .await;
                        }
                        continue;
                    }
                    if sessions.len() >= 64 {
                        if let Some(id) = id {
                            send_error(
                                &out,
                                id,
                                -32001,
                                "Too many open sessions; start another ACP connection.",
                            )
                            .await;
                        }
                        continue;
                    }
                    let mut mcp_failed = false;
                    for (name, server) in &servers {
                        if host.mcp_add(name, server.clone()).is_err() {
                            mcp_failed = true;
                            break;
                        }
                    }
                    if mcp_failed {
                        if let Some(id) = id {
                            send_error(&out, id, -32602, "Invalid session or MCP configuration.")
                                .await;
                        }
                        continue;
                    }
                    match host.create_session(dir, None).await {
                        Ok(view) => {
                            sessions.insert(view.meta.id.clone(), Arc::new(AtomicBool::new(false)));
                            if let Some(id) = id {
                                send_result(&out, id, json!({"sessionId": view.meta.id})).await;
                            }
                        }
                        Err(_) => {
                            if let Some(id) = id {
                                send_error(
                                    &out,
                                    id,
                                    -32602,
                                    "Invalid session or MCP configuration.",
                                )
                                .await;
                            }
                        }
                    }
                }
            }
            "session/prompt" => {
                let session_id = params["sessionId"].as_str().unwrap_or("").to_owned();
                let Some(active) = sessions.get(&session_id).cloned() else {
                    if let Some(id) = id {
                        send_error(
                            &out,
                            id,
                            -32602,
                            "Unknown sessionId; create or load the session first.",
                        )
                        .await;
                    }
                    continue;
                };
                if active.swap(true, Ordering::SeqCst) {
                    if let Some(id) = id {
                        send_error(
                            &out,
                            id,
                            -32000,
                            "A prompt is already running in this session.",
                        )
                        .await;
                    }
                    continue;
                }
                let (text, images) = match parse_prompt(params.get("prompt")) {
                    Ok(content) => content,
                    Err(error) => {
                        active.store(false, Ordering::SeqCst);
                        if let Some(id) = id {
                            send_error(&out, id, -32602, &error).await;
                        }
                        continue;
                    }
                };
                let host = host.clone();
                let out = out.clone();
                let sid = session_id.clone();
                tokio::spawn(async move {
                    let (tx, mut rx) = tokio::sync::mpsc::channel::<GeneralEvent>(64);
                    let emitter = super::committed_events(move |event: GeneralEvent| {
                        jeeves::workbench::forward_event(&tx, event);
                    });
                    let event_out = out.clone();
                    let event_sid = sid.clone();
                    let pump = tokio::spawn(async move {
                        let mut tool_text: HashMap<String, String> = HashMap::new();
                        while let Some(event) = rx.recv().await {
                            let update = match event {
                                GeneralEvent::TextDelta { delta } => json!({
                                    "sessionUpdate": "agent_message_chunk",
                                    "content": {"type": "text", "text": delta}
                                }),
                                GeneralEvent::ReasoningDelta { delta } => json!({
                                    "sessionUpdate": "agent_thought_chunk",
                                    "content": {"type": "text", "text": delta}
                                }),
                                GeneralEvent::ToolStart { id, command } => {
                                    tool_text.insert(id.clone(), String::new());
                                    json!({
                                        "sessionUpdate": "tool_call",
                                        "toolCallId": id,
                                        "title": command,
                                        "kind": "execute",
                                        "status": "in_progress",
                                        "rawInput": {"command": command}
                                    })
                                }
                                GeneralEvent::ToolOutput { id, delta, .. } => {
                                    let text = tool_text.entry(id.clone()).or_default();
                                    text.push_str(&delta);
                                    if text.len() > 20_000 {
                                        let cut = text.ceil_char_boundary(text.len() - 20_000);
                                        text.drain(..cut);
                                    }
                                    json!({
                                        "sessionUpdate": "tool_call_update",
                                        "toolCallId": id,
                                        "status": "in_progress",
                                        "content": [{"type": "content", "content": {"type": "text", "text": text.clone()}}]
                                    })
                                }
                                GeneralEvent::ToolEnd { id, ok, output, .. } => {
                                    tool_text.remove(&id);
                                    json!({
                                        "sessionUpdate": "tool_call_update",
                                        "toolCallId": id,
                                        "status": if ok { "completed" } else { "failed" },
                                        "rawOutput": output,
                                        "content": [{"type": "content", "content": {"type": "text", "text": output}}]
                                    })
                                }
                                _ => continue,
                            };
                            send_message(
                                &event_out,
                                json!({
                                    "jsonrpc": "2.0",
                                    "method": "session/update",
                                    "params": {"sessionId": event_sid, "update": update}
                                }),
                            )
                            .await;
                        }
                    });
                    let result = host
                        .send_message_with_images(&sid, &text, images, emitter)
                        .await;
                    let _ = pump.await;
                    // A client may issue session/load as soon as the final
                    // reply is visible on stdout. Publish idle first.
                    active.store(false, Ordering::SeqCst);
                    match result {
                        Ok(turn) => {
                            if turn.status == "waiting_for_user" {
                                let d = host.session_extras(&sid).await.unwrap_or_default();
                                send_message(&out,json!({"jsonrpc":"2.0","method":"session/update","params":{
                                    "sessionId":sid,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text",
                                    "text":format!("Waiting for a decision in Jeeves · {}\n{}",sid,d["decision"])}}}})).await;
                            }
                            let stop_reason = if turn.status == "cancelled" {
                                "cancelled"
                            } else {
                                "end_turn"
                            };
                            if let Some(id) = id {
                                send_result(&out, id, json!({"stopReason": stop_reason})).await;
                            }
                        }
                        Err(_) => {
                            if let Some(id) = id {
                                send_error(
                                    &out,
                                    id,
                                    -32603,
                                    "The turn failed or reached a usage limit.",
                                )
                                .await;
                            }
                        }
                    }
                });
            }
            "session/cancel" | "$/cancelRequest" => {
                if let Some(sid) = params["sessionId"].as_str() {
                    host.interrupt(sid);
                }
                if let Some(id) = id {
                    send_result(&out, id, Value::Null).await;
                }
            }
            "authenticate" | "logout" => {
                if let Some(id) = id {
                    send_result(&out, id, Value::Null).await;
                }
            }
            _ => {
                if has_id && let Some(id) = id {
                    send_error(&out, id, -32601, "Method not found").await;
                }
            }
        }
    }
    Ok(0)
}
