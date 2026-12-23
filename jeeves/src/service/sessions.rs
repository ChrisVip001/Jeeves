use super::*;

fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn export_markdown(view: &GeneralSessionView) -> String {
    let meta = &view.meta;
    let mut out = format!(
        "# {}\n\n- Model: {}/{}\n- Workspace: {}\n- Updated: {}\n\n",
        meta.title, meta.provider, meta.model, meta.cwd, meta.updated_at
    );
    for entry in &view.transcript {
        match entry {
            TranscriptEntry::Decision { text, subject, .. } => {
                out.push_str(&format!("## Decision\n\n{subject}\n\n{text}\n\n"))
            }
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

pub fn export_html(view: &GeneralSessionView) -> String {
    let meta = &view.meta;
    let mut body = String::new();
    for entry in &view.transcript {
        match entry {
            TranscriptEntry::Decision {text,subject,..} => body.push_str(&format!("<section><label>Decision</label><pre>{}\n{}</pre></section>", html_escape(subject),html_escape(text))),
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

pub(super) fn ui_scope(host: &GeneralHost, config: &crate::GeneralConfig) -> String {
    // Model lists belong to the connection (provider, endpoint, credentials),
    // not to one selected model. Keeping the model out of the scope lets old
    // sessions share a refreshed catalog with new ones.
    let identity = format!(
        "{}|{}|{}|{}",
        config.provider.as_str(),
        config.api_base.clone().unwrap_or_default(),
        config.api_key_env.clone().unwrap_or_default(),
        config.auth,
    );
    let identity = host
        .plan_scope(config)
        .map(|s| format!("{identity}|{s}"))
        .unwrap_or(identity);
    format!("{:x}", stable_hash(&identity))
}

pub(super) async fn ui_state(host: &GeneralHost, id: &str) -> Result<Value, String> {
    let (view, config, extras) = host.session_snapshot(id).await?;
    Ok(ui_state_from_snapshot(host, &view, &config, &extras))
}

pub(super) fn ui_state_from_snapshot(
    host: &GeneralHost,
    view: &GeneralSessionView,
    config: &crate::GeneralConfig,
    extras: &Value,
) -> Value {
    let meta = &view.meta;
    let project = session_project_path(meta);
    let project = if project.trim().is_empty() {
        Value::Null
    } else {
        json!(canonical_path_string(&project))
    };
    let (efforts, reasoning) = host.model_selection(config);
    let context_tokens = extras["last_input_tokens"].as_u64().unwrap_or(0);
    let cost = if meta.cost_known && meta.cost_usd > 0.0 {
        format!("${:.4}", meta.cost_usd)
    } else {
        String::new()
    };
    json!({
        "id": meta.id,
        "title": meta.title,
        "cwd": meta.cwd,
        "shell": meta.shell,
        "busy": extras["busy"],
        "active_turn_id": extras["active_turn_id"],
        "decision": extras["decision"],
        "confirm_all": extras["confirm_all"],
        "project": project,
        "stopping": false,
        "retry": null,
        "transport_notice": null,
        "elsewhere": false,
        "pinned": meta.pinned,
        "archived": meta.archived,
        "image_max_bytes": 4_000_000,
        "model": config.model,
        "reasoning_effort": reasoning,
        "efforts": efforts,
        "progress_updates": extras["progress_updates"].as_bool().unwrap_or(true),
        "next_question": extras["next_question"].as_bool().unwrap_or(false),
        "suggestion_turn": extras["suggestion_turn"],
        "provider": config.provider.as_str(),
        "models_scope": ui_scope(host,config),
        "connection": "current",
        "needs_reauthorization": credential_overview(host, config)["needs_reauthorization"],
        "account": service_label(config),
        "service": service_label(config),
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
        "queued": extras["pending"],
        "queued_messages": ui_queue(host, &meta.id),
        "pending": {},
    })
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
            TranscriptEntry::Decision { text, .. } | TranscriptEntry::User { text } => {
                let mut user = json!({
                    "type": "user", "text": text, "queued": false, "images": 0, "pictures": [],
                    "at": view.meta.updated_at / 1000,
                });
                if let TranscriptEntry::Decision {
                    request_id,
                    action,
                    subject,
                    ..
                } = entry
                {
                    user["decision"] = json!({"id":request_id,"action":action,"subject":subject});
                }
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
