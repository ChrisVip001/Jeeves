use super::*;
use serde_json::{Value, json};

pub async fn replay(
    server: &dyn AssistantHost,
    (session, key): (&str, &str),
    input: &str,
    id: RequestId,
    sink: &dyn EventOutlet,
) -> Result<(), ErrorObject> {
    let receipt = jeeves_state::interactions::get(server.pool(), session, key)
        .await
        .map_err(internal)?;
    if receipt.input_json != input {
        return Err(invalid("Message identity was reused with different input"));
    }
    if receipt.state == "claimed" {
        let rows = jeeves_state::interactions::claimed_tasks(server.pool(), session, key)
            .await
            .map_err(internal)?;
        if !rows.is_empty() {
            let p: InteractionStartParams = serde_json::from_str(input).map_err(internal)?;
            let tasks = rows
                .iter()
                .map(|(id, title)| format!("{title} ({id})"))
                .collect::<Vec<_>>()
                .join("、");
            let reply = format!("已找回这条消息提交到的事项：{tasks}。请在原事项查看进度。");
            return acknowledge(server, &p, id, sink, reply, Instant::now()).await;
        }
    }
    if receipt.state != "completed" {
        return Err(invalid(receipt.error.unwrap_or_else(|| {
            "Previous submission is unfinished; inspect task progress before resubmitting".into()
        })));
    }
    let events: Vec<ServerNotification> =
        serde_json::from_str(receipt.events_json.as_deref().unwrap_or("[]")).map_err(internal)?;
    for event in events {
        sink.notification(event);
    }
    let result = serde_json::from_str(
        receipt
            .result_json
            .as_deref()
            .ok_or_else(|| internal("Missing interaction receipt"))?,
    )
    .map_err(internal)?;
    respond(sink, id, result);
    Ok(())
}

/// Existing engine notifications remain live; the response follows durable receipt commit.
pub(super) async fn conversation(
    server: &dyn AssistantHost,
    p: &InteractionStartParams,
    id: RequestId,
    sink: &dyn EventOutlet,
    interaction_tool: Option<&jeeves_tools::Tool>,
    tier: Option<String>,
    use_inline_task: bool,
) -> Result<(), ErrorObject> {
    let params = TurnStartParams {
        session_id: Some(p.session_id.clone()),
        message: p.message.clone(),
        stream: Some(true),
        cwd: p.cwd.clone(),
        local_source_scope: p.local_source_scope.clone(),
        tier,
        attachments: p.attachments.clone(),
        ..Default::default()
    };
    let turn_id = server
        .execute_conversation_turn(
            params,
            sink,
            jeeves_exec_autonomous::turn_entry::ConversationTurn {
                message_id: &p.message_id,
                channel: p.source.is_some(),
                use_inline_task: use_inline_task && p.source.is_none(),
            },
            interaction_tool,
        )
        .await?;
    respond(sink, id, json!({"turnId":turn_id}));
    Ok(())
}

pub async fn started(
    server: &dyn AssistantHost,
    sink: &dyn EventOutlet,
    started: TurnStartedNotification,
) -> Result<(), ErrorObject> {
    let event = ServerNotification::TurnStarted(started.clone());
    jeeves_state::interactions::record_start(
        server.pool(),
        &started.session_id,
        &started.turn_id,
        &serde_json::to_string(&event).map_err(internal)?,
    )
    .await
    .map_err(internal)?;
    sink.notification(event);
    Ok(())
}

pub async fn started_tasks(
    server: &dyn AssistantHost,
    session: &str,
    turn: &str,
) -> Result<Vec<String>, ErrorObject> {
    jeeves_state::interactions::started_tasks(server.pool(), session, turn)
        .await
        .map_err(internal)
}

pub(super) async fn acknowledge(
    server: &dyn AssistantHost,
    p: &InteractionStartParams,
    id: RequestId,
    sink: &dyn EventOutlet,
    reply: String,
    started: Instant,
) -> Result<(), ErrorObject> {
    let turn_id = jeeves_protocol::interaction_turn_id(&p.message_id, p.source.is_some());
    let meta = TurnMeta {
        iterations: 0,
        latency_ms: crate::workbench::narrow(started.elapsed().as_millis() as i64),
        tools: vec![],
        model: None,
        provider: None,
        usage: None,
        interrupted: false,
        guard_hits: 0,
        guard_note: None,
        retries: 0,
        goal_status: None,
        goal_rounds: 0,
        route_reason: None,
        started_tasks: started_tasks(server, &p.session_id, &turn_id).await?,
    };
    let meta_json = serde_json::to_string(&meta).map_err(internal)?;
    let events = vec![
        ServerNotification::TurnStarted(TurnStartedNotification {
            turn_id: turn_id.clone(),
            session_id: p.session_id.clone(),
            user_message: p.message.clone(),
            ts: chrono::Local::now().to_rfc3339(),
        }),
        ServerNotification::TurnCompleted(Box::new(TurnCompletedNotification {
            turn_id: turn_id.clone(),
            reply: reply.clone(),
            iterations: 0,
            usage: meta.usage.clone(),
            meta,
        })),
    ];
    let result = json!({"turnId":turn_id});
    jeeves_state::interactions::record_exchange(
        server.pool(),
        jeeves_state::chat::Exchange {
            user: &p.message,
            steers: &[],
            assistant: &reply,
            session_id: &p.session_id,
            source: "interaction",
            meta: Some(&meta_json),
            task_id: None,
        },
        jeeves_state::interactions::Completion {
            turn: &turn_id,
            close_checkpoint: false,
            result: &result.to_string(),
            event: &serde_json::to_string(&events[1]).map_err(internal)?,
            origin: jeeves_state::interactions::Origin::Acknowledgement(
                &serde_json::to_string(&events[0]).map_err(internal)?,
            ),
        },
    )
    .await
    .map_err(internal)?;
    let settings = server.settings();
    let ledger_sink = crate::workbench::ledger_writer::LedgerSink::new(
        &settings.home,
        settings.ledger_inline_max.max(0) as usize,
    );
    let entries = crate::workbench::ledger_writer::entries_for_turn(
        &ledger_sink,
        &p.session_id,
        &turn_id,
        &p.message,
        &[],
        &reply,
    );
    if let Err(error) = server
        .ledger()
        .append(&p.session_id, &turn_id, &entries, &p.message)
        .await
    {
        eprintln!("(jeeves) interaction ledger write failed: {error}");
    }

    for event in events {
        sink.notification(event);
    }
    respond(sink, id, result);
    Ok(())
}
fn respond(sink: &dyn EventOutlet, id: RequestId, result: Value) {
    sink.response(JsonRpcMessage::Response(JsonRpcResponse {
        jsonrpc: JSONRPC_VERSION.into(),
        id,
        result,
    }));
}
