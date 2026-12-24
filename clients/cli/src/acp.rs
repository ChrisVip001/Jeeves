//! ACP v1 agent over stdio for `jeeves acp` (newline-delimited JSON-RPC).
//! Sessions load, prompts stream updates, and cancellation interrupts the host turn.
use jeeves::workbench::{DecisionAction, DecisionReply};
use jeeves::{GeneralEvent, GeneralHost, GeneralTurn, TranscriptEntry};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

type Output = Arc<tokio::sync::Mutex<tokio::io::BufWriter<tokio::io::Stdout>>>;

#[derive(Default)]
struct PendingPermissions {
    next: AtomicU64,
    waiting: Mutex<HashMap<String, (String, tokio::sync::oneshot::Sender<Value>)>>,
}

impl PendingPermissions {
    fn decline_session(&self, session_id: &str) {
        let drained: Vec<_> = {
            let mut guard = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
            let keys: Vec<String> = guard
                .iter()
                .filter(|(_, (sid, _))| sid == session_id)
                .map(|(key, _)| key.clone())
                .collect();
            keys.into_iter()
                .filter_map(|key| guard.remove(&key))
                .collect()
        };
        for (_, tx) in drained {
            let _ = tx.send(json!({"result": {"outcome": {"optionId": "decline"}}}));
        }
    }

    async fn ask(&self, out: &Output, session_id: &str, decision: &Value) -> Option<Value> {
        let id = format!(
            "jeeves-perm-{}",
            self.next.fetch_add(1, Ordering::SeqCst) + 1
        );
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.waiting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.clone(), (session_id.to_owned(), tx));
        let kind = decision["kind"].as_str().unwrap_or("approval");
        let approve_label = if kind == "review" {
            "Accept"
        } else {
            "Allow once"
        };
        let commands = decision["commands"].clone();
        let mut options =
            vec![json!({"optionId": "approve", "name": approve_label, "kind": "allow_once"})];
        if kind == "approval"
            && decision["session_allow"].as_bool() == Some(true)
            && decision["origin"].as_str() != Some("confirm_all")
        {
            options.push(json!({
                "optionId": "approve_session",
                "name": "Allow this category for this session",
                "kind": "allow_always"
            }));
        }
        options.push(json!({"optionId": "decline", "name": "Decline", "kind": "reject_once"}));
        let params = json!({
            "sessionId": session_id,
            "toolCall": {
                "toolCallId": format!("decision-{}", decision["id"].as_str().unwrap_or("pending")),
                "title": decision["prompt"].as_str().unwrap_or("Approve command"),
                "kind": "execute",
                "rawInput": {
                    "commands": commands,
                    "commands_preview": commands,
                    "category": decision["category"],
                    "target": decision["target"],
                },
            },
            "options": options
        });
        send_message(
            out,
            json!({"jsonrpc": "2.0", "id": id, "method": "session/request_permission", "params": params}),
        )
        .await;
        match tokio::time::timeout(std::time::Duration::from_secs(3600), rx).await {
            Ok(Ok(value)) => Some(value),
            _ => {
                self.waiting
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&id);
                None
            }
        }
    }
}

enum Phase {
    Message(String, Vec<String>),
    Decision(DecisionReply),
}

async fn stream_events(
    out: Output,
    sid: String,
    mut rx: tokio::sync::mpsc::Receiver<GeneralEvent>,
) {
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
            &out,
            json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {"sessionId": sid, "update": update}
            }),
        )
        .await;
    }
}

async fn run_phase(
    host: &GeneralHost,
    out: &Output,
    sid: &str,
    phase: Phase,
) -> Result<GeneralTurn, String> {
    let (tx, rx) = tokio::sync::mpsc::channel::<GeneralEvent>(64);
    let emitter = super::committed_events(move |event: GeneralEvent| {
        jeeves::workbench::forward_event(&tx, event);
    });
    let pump = tokio::spawn(stream_events(out.clone(), sid.to_owned(), rx));
    let result = match phase {
        Phase::Message(text, images) => {
            host.send_message_with_images(sid, &text, images, emitter)
                .await
        }
        Phase::Decision(reply) => host.resume_decision(sid, reply, emitter).await,
    };
    let _ = pump.await;
    result
}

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
    let pending_permissions = Arc::new(PendingPermissions::default());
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
        if message.is_object()
            && message.get("jsonrpc").and_then(Value::as_str) == Some("2.0")
            && message.get("method").is_none()
        {
            if let Some(id) = message.get("id") {
                let key = id
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| id.to_string());
                if let Some((_, tx)) = pending_permissions
                    .waiting
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&key)
                {
                    let _ = tx.send(message.clone());
                    continue;
                }
            }
            send_error(
                &out,
                message.get("id").cloned().unwrap_or(Value::Null),
                -32600,
                "Invalid request",
            )
            .await;
            continue;
        }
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
                let pending = pending_permissions.clone();
                tokio::spawn(async move {
                    let mut result =
                        run_phase(&host, &out, &sid, Phase::Message(text, images)).await;
                    while matches!(&result, Ok(turn) if turn.status == "waiting_for_user") {
                        let extras = host.session_extras(&sid).await.unwrap_or_default();
                        let decision = extras["decision"].clone();
                        if decision.is_null() {
                            break;
                        }
                        let kind = decision["kind"].as_str().unwrap_or("");
                        if kind != "approval" && kind != "review" {
                            send_message(&out,json!({"jsonrpc":"2.0","method":"session/update","params":{
                                "sessionId":sid.clone(),"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text",
                                "text":format!("Waiting for a decision in Jeeves · {}\n{}",sid,crate::decision_summary(&decision))}}}})).await;
                            break;
                        }
                        let Some(response) = pending.ask(&out, &sid, &decision).await else {
                            break;
                        };
                        let option = response["result"]["outcome"]["optionId"]
                            .as_str()
                            .or_else(|| response["result"]["optionId"].as_str())
                            .unwrap_or("decline");
                        let request_id = decision["id"].as_str().unwrap_or("").to_owned();
                        let action = match (option, kind) {
                            ("approve", "review") => Some(DecisionAction::Accept),
                            ("approve", _) => Some(DecisionAction::Approve),
                            ("approve_session", "approval") => Some(DecisionAction::ApproveSession),
                            _ => None,
                        };
                        if let Some(action) = action {
                            let reply = DecisionReply {
                                id: request_id,
                                action,
                                text: String::new(),
                            };
                            result = run_phase(&host, &out, &sid, Phase::Decision(reply)).await;
                        } else {
                            let reply = DecisionReply {
                                id: request_id,
                                action: DecisionAction::Decline,
                                text: String::new(),
                            };
                            if let Err(error) = host.decline_decision(&sid, &reply).await {
                                result = Err(error);
                            } else if let Ok(session) = host.session(&sid).await {
                                result = Ok(GeneralTurn {
                                    evidence: jeeves::ExecutionEvidence::default(),
                                    session,
                                    status: "cancelled".into(),
                                    answer: None,
                                    model_calls: 0,
                                    input_tokens: 0,
                                    output_tokens: 0,
                                });
                            } else {
                                result = Err("declined".into());
                            }
                            break;
                        }
                    }
                    // A client may issue session/load as soon as the final
                    // reply is visible on stdout. Publish idle first.
                    active.store(false, Ordering::SeqCst);
                    match result {
                        Ok(turn) => {
                            let stop_reason = if turn.status == "cancelled"
                                || turn.status == "waiting_for_user"
                            {
                                "cancelled"
                            } else {
                                "end_turn"
                            };
                            if let Some(id) = id {
                                send_result(&out, id, json!({"stopReason": stop_reason})).await;
                            }
                        }
                        Err(message) => {
                            if let Some(id) = id {
                                send_error(
                                    &out,
                                    id,
                                    -32603,
                                    &format!("The turn failed: {message}"),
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
                    pending_permissions.decline_session(sid);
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
