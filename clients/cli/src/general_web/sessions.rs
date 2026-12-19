use super::*;

fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub(super) fn export_markdown(view: &GeneralSessionView) -> String {
    let meta = &view.meta;
    let mut out = format!(
        "# {}\n\n- Model: {}/{}\n- Workspace: {}\n- Updated: {}\n\n",
        meta.title, meta.provider, meta.model, meta.cwd, meta.updated_at
    );
    for entry in &view.transcript {
        match entry {
            TranscriptEntry::User { text } => out.push_str(&format!("## User\n\n{text}\n\n")),
            TranscriptEntry::Assistant { text } => {
                out.push_str(&format!("## General\n\n{text}\n\n"))
            }
            TranscriptEntry::Tool {
                command,
                status,
                output,
                ..
            } => out.push_str(&format!(
                "### Tool: bash\n\n```console\n$ {command}\n[{status}]\n{output}\n```\n\n"
            )),
            TranscriptEntry::Error { message } => out.push_str(&format!("> Error: {message}\n\n")),
            TranscriptEntry::Compaction { note } => out.push_str(&format!("> Note: {note}\n\n")),
            TranscriptEntry::Shell {
                command,
                output,
                rc,
                shared,
            } => out.push_str(&format!(
                "```console\n$ !{command}\n{output}\n[rc {} · {}]\n```\n\n",
                rc.map_or_else(|| "signal".to_owned(), |code| code.to_string()),
                if *shared { "shared" } else { "local" }
            )),
        }
    }
    out
}

pub(super) fn export_html(view: &GeneralSessionView) -> String {
    let meta = &view.meta;
    let mut body = String::new();
    for entry in &view.transcript {
        match entry {
            TranscriptEntry::User { text } => body.push_str(&format!(
                "<section class=\"msg user\"><label>User</label><pre>{}</pre></section>",
                html_escape(text)
            )),
            TranscriptEntry::Assistant { text } => body.push_str(&format!(
                "<section class=\"msg assistant\"><label>General</label><pre>{}</pre></section>",
                html_escape(text)
            )),
            TranscriptEntry::Tool {
                command,
                status,
                output,
                ..
            } => body.push_str(&format!(
                "<section class=\"msg tool\"><label>bash · {}</label><pre>$ {}\n\n{}</pre></section>",
                html_escape(status),
                html_escape(command),
                html_escape(output)
            )),
            TranscriptEntry::Error { message } => body.push_str(&format!(
                "<section class=\"msg error\"><pre>{}</pre></section>",
                html_escape(message)
            )),
            TranscriptEntry::Compaction { note } => body.push_str(&format!(
                "<section class=\"msg tool\"><label>Context</label><pre>{}</pre></section>",
                html_escape(note)
            )),
            TranscriptEntry::Shell {
                command,
                output,
                rc,
                shared,
            } => body.push_str(&format!(
                "<section class=\"msg tool\"><label>! {} · {} · rc {}</label><pre>{}</pre></section>",
                html_escape(command),
                if *shared { "shared" } else { "local" },
                rc.map_or_else(|| "signal".to_owned(), |code| code.to_string()),
                html_escape(output)
            )),
        }
    }
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>{title}</title><style>\
body{{font:15px/1.55 ui-sans-serif,system-ui,-apple-system,sans-serif;margin:0;background:#0b0d10;color:#e6e8eb}}\
main{{max-width:880px;margin:0 auto;padding:28px}}\
header{{border-bottom:1px solid #1f242b;margin-bottom:20px}}h1{{font-size:20px;margin:0 0 8px}}\
p.meta{{color:#8b939c;font-size:12px}}\
section.msg{{border:1px solid #1f242b;border-radius:10px;padding:12px 14px;margin:10px 0;background:#11151a}}\
section.user{{background:#151b22}}section.error{{border-color:#5b2429;background:#2a1416}}\
label{{display:block;font-size:11px;text-transform:uppercase;letter-spacing:.06em;color:#8b939c;margin-bottom:6px}}\
pre{{margin:0;white-space:pre-wrap;word-break:break-word;font:inherit}}\
section.tool pre{{font:12.5px/1.5 ui-monospace,SFMono-Regular,Menlo,monospace}}\
</style></head><body><main><header><h1>{title}</h1><p class=\"meta\">{provider}/{model} · {cwd}</p></header>{body}</main></body></html>",
        title = html_escape(&meta.title),
        provider = html_escape(&meta.provider),
        model = html_escape(&meta.model),
        cwd = html_escape(&meta.cwd),
        body = body
    )
}

pub(super) fn safe_filename(title: &str) -> String {
    let clean: String = title
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
                ch
            } else {
                '-'
            }
        })
        .collect();
    let clean = clean.trim_matches('-').to_owned();
    if clean.is_empty() {
        "session".to_owned()
    } else {
        clean.chars().take(60).collect()
    }
}

fn ui_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn ui_scope(config: &agent_local::GeneralConfig) -> String {
    let identity = format!(
        "{}|{}|{}|{}|{}",
        config.provider.as_str(),
        config.model,
        config.api_base.clone().unwrap_or_default(),
        config.api_key_env.clone().unwrap_or_default(),
        config.auth,
    );
    format!("{:x}", stable_hash(&identity))
}

pub(super) async fn ui_state(host: &GeneralHost, id: &str) -> Result<Value, String> {
    let view = host.session(id).await?;
    let config = host
        .session_config(id)
        .await
        .unwrap_or_else(|_| host.config());
    let extras = host.session_extras(id).await.unwrap_or_else(|_| json!({}));
    let settings = host.settings();
    let meta = &view.meta;
    let busy = host.is_busy(id);
    let project = session_project_path(meta);
    let project = if project.trim().is_empty() {
        Value::Null
    } else {
        json!(canonical_path_string(&project))
    };
    let context_tokens = extras["last_input_tokens"].as_u64().unwrap_or(0);
    let cost = if meta.cost_known && meta.cost_usd > 0.0 {
        format!("${:.4}", meta.cost_usd)
    } else {
        String::new()
    };
    Ok(json!({
        "id": meta.id,
        "title": meta.title,
        "cwd": meta.cwd,
        "shell": meta.shell,
        "busy": busy,
        "project": project,
        "stopping": false,
        "retry": null,
        "transport_notice": null,
        "elsewhere": false,
        "pinned": meta.pinned,
        "archived": meta.archived,
        "image_max_bytes": 4_000_000,
        "model": config.model,
        "reasoning_effort": config.reasoning,
        "efforts": ["low", "medium", "high"],
        "compaction": config.compaction,
        "effective_compaction": config.effective_compaction(),
        "progress_updates": settings.progress_updates,
        "next_question": extras["next_question"].as_bool().unwrap_or(false),
        "suggestion_turn": extras["suggestion_turn"],
        "provider": config.provider.as_str(),
        "models_scope": ui_scope(&config),
        "connection": "current",
        "account": service_label(&config),
        "service": service_label(&config),
        "context_tokens": context_tokens,
        "context_window": config.context_window,
        "context_share": null,
        "cost": cost,
        "model_calls": meta.model_calls,
        "since": null,
        "steer": true,
        "commands": 0,
        "items": view.transcript.len(),
        "undo_off": false,
        "queued": host.pending_messages(id),
        "queued_messages": ui_queue(host, id),
        "pending": {},
    }))
}

// Queue updates cannot wait for the session lock held by the running turn.
pub(super) fn ui_queue(host: &GeneralHost, id: &str) -> Vec<Value> {
    host.steering_messages(id)
        .into_iter()
        .map(|text| json!({"text":text,"mode":"steer"}))
        .chain(
            host.pending_messages(id)
                .into_iter()
                .map(|text| json!({"text":text,"mode":"queue"})),
        )
        .collect()
}

pub(super) fn ui_history_from_view(view: &GeneralSessionView, extras: &Value) -> Vec<Value> {
    let turns: Vec<_> = extras["checkpoints"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            Some((
                item["transcript_index"].as_u64()? as usize,
                item["n"].as_u64()?,
            ))
        })
        .collect();
    let mut out = Vec::new();
    for (index, entry) in view.transcript.iter().enumerate() {
        match entry {
            TranscriptEntry::User { text } => {
                let mut user = json!({
                    "type": "user", "text": text, "queued": false, "images": 0, "pictures": [],
                    "at": view.meta.updated_at / 1000,
                });
                // Only a checkpoint starts a turn. Don't assign undo targets to
                // in-turn guidance or to messages older than retained snapshots.
                if let Ok(pos) = turns.binary_search_by_key(&index, |t| t.0) {
                    user["n"] = json!(turns[pos].1);
                } else if turns.first().is_some_and(|t| index > t.0) {
                    user["queued"] = json!(true);
                }
                out.push(user);
            }
            TranscriptEntry::Assistant { text } => {
                out.push(
                    json!({"type": "assistant", "text": text, "at": view.meta.updated_at / 1000}),
                );
            }
            TranscriptEntry::Tool {
                id,
                command,
                status,
                output,
            } => {
                let running = status == "running";
                let ok = !status.starts_with("failed") && !running && status != "unconfirmed";
                out.push(json!({
                    "type": "tool",
                    "name": "bash",
                    "args": {"command": command},
                    "id": id,
                    "done": !running,
                    "ok": ok,
                    "status": if running { "" } else { status },
                    "output": output.chars().take(6000).collect::<String>(),
                }));
            }
            TranscriptEntry::Error { message } => {
                out.push(json!({"type": "turn_end", "status": "error", "summary": message}));
            }
            TranscriptEntry::Compaction { note } => {
                out.push(json!({"type": "compaction", "note": note}));
            }
            TranscriptEntry::Shell {
                command,
                output,
                rc,
                shared,
            } => {
                out.push(json!({
                    "type": "shell",
                    "command": command,
                    "output": output.chars().take(6000).collect::<String>(),
                    "rc": rc,
                    "shared": shared,
                }));
            }
        }
    }
    out
}

pub(super) fn ui_sent_texts(view: &GeneralSessionView) -> Vec<String> {
    view.transcript
        .iter()
        .filter_map(|entry| match entry {
            TranscriptEntry::User { text } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

pub(super) fn spawn_ui_turn(
    host: GeneralHost,
    info: Arc<ServerInfo>,
    id: String,
    text: String,
    images: Vec<String>,
    next_n: u64,
    image_count: usize,
) {
    tokio::spawn(async move {
        let (tx, mut rx) = tokio::sync::mpsc::channel::<GeneralEvent>(64);
        let host_run = host.clone();
        let info_run = info.clone();
        let id_run = id.clone();
        let tx_run = tx.clone();
        drop(tx);
        let runner = tokio::spawn(async move {
            let mut next_text = text;
            let mut next_images = images;
            loop {
                let emitter_tx = tx_run.clone();
                let emitter = Arc::new(move |event: GeneralEvent| {
                    super::super::forward_event(&emitter_tx, event);
                });
                let result = host_run
                    .send_message_with_images(&id_run, &next_text, next_images, emitter)
                    .await;
                // A concurrent request that failed to acquire the turn must
                // not drain another running task's messages.
                if result.is_err() && host_run.is_busy(&id_run) {
                    return result;
                }
                // Guidance arriving during the final response wasn't read. It
                // must not silently steer the next task. Return it to the draft.
                let mut unsent = host_run.take_queued(&id_run);
                let next = if matches!(&result, Ok(turn) if turn.status == "completed") {
                    host_run.take_pending(&id_run)
                } else {
                    while let Some(text) = host_run.take_pending(&id_run) {
                        unsent.push(text);
                    }
                    None
                };
                if !unsent.is_empty() {
                    publish_event(
                        &info_run,
                        &id_run,
                        json!({"type":"returned", "texts":unsent}),
                    );
                }
                if let Some(follow_up) = next {
                    next_text = follow_up;
                    next_images = Vec::new();
                    continue;
                }
                return result;
            }
        });
        let mut next_n = next_n;
        let mut model_call_open = false;
        let mut message_images = image_count;
        let mut in_turn = false;
        let mut reported_error = false;
        while let Some(event) = rx.recv().await {
            let mut events: Vec<Value> = Vec::new();
            match event {
                GeneralEvent::User { text } => {
                    model_call_open = false;
                    let images = message_images;
                    message_images = 0;
                    let mut user = json!({
                        "type": "user", "text": text, "queued": in_turn,
                        "images": images, "pictures": [], "at": ui_now(),
                    });
                    if in_turn {
                        events.push(
                            json!({"type":"queue_changed", "queued_messages":ui_queue(&host, &id)}),
                        );
                    } else {
                        user["n"] = json!(next_n);
                        next_n += 1;
                        in_turn = true;
                    }
                    events.push(user);
                }
                GeneralEvent::StreamReset => {
                    model_call_open = false;
                    events.push(json!({"type":"stream_reset"}));
                }
                GeneralEvent::TextDelta { delta } => {
                    if !model_call_open {
                        events.push(json!({"type": "model_call"}));
                        model_call_open = true;
                    }
                    events.push(json!({"type": "text", "delta": delta}));
                }
                GeneralEvent::ReasoningDelta { delta } => {
                    events.push(json!({"type": "reasoning", "delta": delta}));
                }
                GeneralEvent::ToolStart {
                    id: tool_id,
                    command,
                } => {
                    if !model_call_open {
                        events.push(json!({"type": "model_call"}));
                        model_call_open = true;
                    }
                    events.push(json!({
                        "type": "tool_start",
                        "name": "bash",
                        "args": {"command": command},
                        "id": tool_id,
                    }));
                }
                GeneralEvent::ToolOutput {
                    id: tool_id,
                    stream,
                    delta,
                } => {
                    events.push(json!({
                        "type": "tool_output",
                        "id": tool_id,
                        "stream": stream,
                        "delta": delta,
                    }));
                }
                GeneralEvent::ToolEnd {
                    id: tool_id,
                    ok,
                    status,
                    output,
                } => {
                    events.push(json!({
                        "type": "tool_end",
                        "id": tool_id,
                        "ok": ok,
                        "status": status,
                        "output": output,
                    }));
                }
                GeneralEvent::TurnDone { status, answer, .. } => {
                    model_call_open = false;
                    let ui_status = match status.as_str() {
                        "completed" => "replied",
                        "cancelled" => "interrupted",
                        _ => "error",
                    };
                    let summary = if ui_status == "error" {
                        answer.unwrap_or_default()
                    } else {
                        String::new()
                    };
                    in_turn = false;
                    events.push(json!({
                        "type": "turn_end",
                        "status": ui_status,
                        "summary": summary,
                        "at": ui_now(),
                    }));
                }
                GeneralEvent::Error { message } => {
                    reported_error = true;
                    model_call_open = false;
                    in_turn = false;
                    events.push(json!({
                        "type": "turn_end",
                        "status": "error",
                        "summary": message,
                        "at": ui_now(),
                    }));
                }
            }
            for event in events {
                publish_event(&info, &id, event);
            }
        }
        // Admission failures (e.g. a missing key) can happen before a User event.
        let error = match runner.await {
            Ok(Err(error)) if !reported_error => Some(error),
            Err(error) => Some(format!("Turn stopped: {error}")),
            _ => None,
        };
        if let Some(e) = error {
            publish_event(
                &info,
                &id,
                json!({"type":"turn_end","status":"error","summary":e,"not_started":true}),
            );
        }
        if let Ok(state) = ui_state(&host, &id).await {
            publish_event(&info, &id, json!({"type": "idle", "state": state}));
        }
    });
}

/// Defaults apply to omitted options only. A malformed turn must never
/// silently select the most recent checkpoint.
pub(super) struct RewindRequest<'a> {
    pub(super) n: Option<u64>,
    pub(super) what: &'a str,
    pub(super) force: bool,
    pub(super) plan: Option<&'a str>,
}

impl<'a> RewindRequest<'a> {
    pub(super) fn parse(body: &'a Value) -> Result<Self, &'static str> {
        let fields = body.as_object().ok_or("Expected a rewind request.")?;
        let n = fields
            .get("n")
            .map(|v| v.as_u64().ok_or("Invalid turn number."))
            .transpose()?;
        let what = fields
            .get("what")
            .map(|v| v.as_str().ok_or("Invalid rewind scope."))
            .transpose()?
            .unwrap_or("both");
        let force = fields
            .get("force")
            .map(|v| v.as_bool().ok_or("Invalid confirmation."))
            .transpose()?
            .unwrap_or(false);
        let plan = match fields.get("plan") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                value
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or("Invalid preview.")?,
            ),
        };
        Ok(Self {
            n,
            what,
            force,
            plan,
        })
    }
}

#[test]
fn malformed_rewind_is_not_a_request_to_restore_latest() {
    for value in [
        json!(null),
        json!({"n":"oops"}),
        json!({"n":-1}),
        json!({"force":1}),
        json!({"plan":false}),
    ] {
        assert!(RewindRequest::parse(&value).is_err());
    }
    let request = json!({"n":0,"what":"code","plan":"p"});
    let parsed = RewindRequest::parse(&request).unwrap();
    assert_eq!(parsed.n, Some(0));
    assert_eq!(parsed.plan, Some("p"));
    assert!(!parsed.force);
}
