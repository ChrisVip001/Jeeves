use super::*;
use serde_json::{Value, json};

pub(crate) async fn replay(
    server: &Server,
    (session, key): (&str, &str),
    input: &str,
    id: RequestId,
    sink: &EventSink,
) -> Result<(), ErrorObject> {
    let receipt = jeeves_state::interactions::get(&server.engine.pool, session, key)
        .await
        .map_err(internal)?;
    if receipt.input_json != input {
        return Err(invalid("Message identity was reused with different input"));
    }
    if receipt.state == "claimed" {
        let rows: Vec<(String,String)> = sqlx::query_as("SELECT t.id,t.title FROM conversation_handoffs h JOIN agent_tasks t ON t.id=h.task_id WHERE h.session_id=? AND h.message_id=? UNION ALL SELECT t.id,t.title FROM task_amendments a JOIN agent_tasks t ON t.id=a.task_id WHERE t.session_id=? AND a.message_id=?")
            .bind(session).bind(key).bind(session).bind(key).fetch_all(&server.engine.pool).await.map_err(internal)?;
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
    server: &Server,
    p: &InteractionStartParams,
    id: RequestId,
    sink: &EventSink,
    interaction_tool: Option<&jeeves_tools::Tool>,
    tier: Option<String>,
    use_inline_task: bool,
) -> Result<(), ErrorObject> {
    let params = TurnStartParams {
        session_id: Some(p.session_id.clone()),
        message: p.message.clone(),
        stream: Some(true),
        cwd: p.cwd.clone(),
        tier,
        attachments: p.attachments.clone(),
        ..Default::default()
    };
    let outcome = crate::turn::execute_turn(
        server,
        params,
        sink,
        crate::turn::Origin::Conversation(
            crate::turn::ConversationTurn {
                message_id: &p.message_id,
                channel: p.source.is_some(),
                use_inline_task: use_inline_task && p.source.is_none(),
            },
            interaction_tool,
        ),
    )
    .await?;
    respond(sink, id, json!({"turnId":outcome.turn_id}));
    Ok(())
}

pub(crate) async fn started(
    server: &Server,
    sink: &EventSink,
    started: TurnStartedNotification,
) -> Result<(), ErrorObject> {
    let event = ServerNotification::TurnStarted(started.clone());
    jeeves_state::interactions::record_start(
        &server.engine.pool,
        &started.session_id,
        &started.turn_id,
        &serde_json::to_string(&event).map_err(internal)?,
    )
    .await
    .map_err(internal)?;
    sink.notification(event);
    Ok(())
}

pub(crate) async fn started_tasks(
    server: &Server,
    session: &str,
    turn: &str,
) -> Result<Vec<String>, ErrorObject> {
    sqlx::query_scalar("SELECT h.task_id FROM conversation_handoffs h JOIN interaction_receipts i ON i.session_id=h.session_id AND i.message_id=h.message_id WHERE i.session_id=? AND i.turn_id=? ORDER BY h.rowid")
        .bind(session).bind(turn).fetch_all(&server.engine.pool).await.map_err(internal)
}

pub(super) async fn acknowledge(
    server: &Server,
    p: &InteractionStartParams,
    id: RequestId,
    sink: &EventSink,
    reply: String,
    started: Instant,
) -> Result<(), ErrorObject> {
    let turn_id = jeeves_protocol::interaction_turn_id(&p.message_id, p.source.is_some());
    let meta = TurnMeta {
        iterations: 0,
        latency_ms: crate::narrow(started.elapsed().as_millis() as i64),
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
        &server.engine.pool,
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
    let ledger_sink = crate::ledger_writer::LedgerSink::new(
        &settings.home,
        settings.ledger_inline_max.max(0) as usize,
    );
    let entries = crate::ledger_writer::entries_for_turn(
        &ledger_sink,
        &p.session_id,
        &turn_id,
        &p.message,
        &[],
        &reply,
    );
    if let Err(error) = server
        .engine
        .ledger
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
fn respond(sink: &EventSink, id: RequestId, result: Value) {
    sink.response(JsonRpcMessage::Response(JsonRpcResponse {
        jsonrpc: JSONRPC_VERSION.into(),
        id,
        result,
    }));
}
