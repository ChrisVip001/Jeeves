//! Accept web turns and stream their events independently of any one connection.
use super::*;
use crate::GeneralEvent;
use crate::workbench::BusyGuard;
use std::collections::VecDeque;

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
pub(super) struct EventHub {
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

    pub(super) fn history_cursor(&self, session: &str, next_turn: u64) -> u64 {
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

pub(super) fn publish_event(info: &ServerInfo, session: &str, event: Value) {
    if let Ok(mut hub) = info.events.lock() {
        hub.publish(session, &event);
    }
}

use crate::workbench::DecisionReply;

pub(super) async fn submit_decision(
    host: &GeneralHost,
    info: &Arc<ServerInfo>,
    id: &str,
    request: &Request,
) -> Vec<u8> {
    let reply: DecisionReply = match json_body(request)
        .and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))
    {
        Ok(r) => r,
        Err(e) => return bad(e),
    };
    if reply.declined() {
        return match host.decline_decision(id, &reply).await {
            Ok(()) => {
                publish_event(info, id, json!({"type":"decision_closed","id":reply.id}));
                if let Ok(state) = ui_state(host, id).await {
                    publish_event(info, id, json!({"type":"idle","state":state}));
                }
                ok(json!({"result":"declined"}))
            }
            Err(e) => conflict(e),
        };
    }
    let claim = match host.claim_turn(id) {
        Ok(c) => c,
        Err(e) => return conflict(e),
    };
    let next = match host.check_decision_reply(id, &reply).await {
        Ok(n) => n,
        Err(e) => return conflict(e),
    };
    spawn_ui_turn(
        host.clone(),
        Arc::clone(info),
        id.into(),
        Submission::Decision(reply),
        next,
        claim,
    );
    ok(json!({"result":"started"}))
}

pub(super) enum Submission {
    Message(String, Vec<String>),
    Decision(DecisionReply),
}

pub(super) async fn submit_message(
    host: &GeneralHost,
    info: &Arc<ServerInfo>,
    id: &str,
    request: &Request,
) -> Vec<u8> {
    let body = match json_body(request) {
        Ok(body) => body,
        Err(error) => return bad(error),
    };
    let text = body["text"].as_str().unwrap_or("").to_owned();
    let mode = body["mode"].as_str().unwrap_or("steer");
    if !matches!(mode, "steer" | "queue") {
        return bad("Message mode must be steer or queue.");
    }
    let mut images: Vec<String> = Vec::new();
    if let Some(list) = body["images"].as_array() {
        if list.len() > 8 {
            return bad("at most 8 images can be attached to one message");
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
        return bad("message is empty");
    }
    let turn_finished = "The turn finished. Your draft has not been sent.";
    if host.is_busy(id) {
        if let Some(expected) = body.get("expected_turn_id").and_then(Value::as_str) {
            let current = host.active_turn_id(id);
            if current.as_deref() != Some(expected) {
                return reply(
                    "409 Conflict",
                    json!({
                        "error": "turn_changed: the active turn is no longer the one this client saw; the message was not queued.",
                        "reason": "turn_changed",
                        "current_turn_id": current,
                    }),
                );
            }
        }
        if !images.is_empty() {
            return conflict(
                "This session is busy; image messages wait until the current turn finishes.",
            );
        }
        if !host.enqueue_while_busy(id, &text, mode == "queue") {
            return conflict(turn_finished);
        }
        publish_event(
            info,
            id,
            json!({"type":"queue_changed", "queued_messages":ui_queue(host,id)}),
        );
        return ok(json!({"result": "queued"}));
    }
    if body["while_busy"] == true {
        return conflict(turn_finished);
    }
    let claim = match host.claim_turn(id) {
        Ok(claim) => claim,
        Err(error) => return conflict(error),
    };
    if matches!(host.session_meta(id),Ok(Some(m)) if m.decision_id.is_some()) {
        return conflict("Resolve the pending decision first.");
    }
    let next_n = match host.next_turn_number(id).await {
        Ok(next_n) => next_n,
        Err(error) => return not_found(error),
    };
    spawn_ui_turn(
        host.clone(),
        Arc::clone(info),
        id.to_owned(),
        Submission::Message(text, images),
        next_n,
        claim,
    );
    ok(json!({"result": "started"}))
}

pub(super) fn spawn_ui_turn(
    host: GeneralHost,
    info: Arc<ServerInfo>,
    id: String,
    submission: Submission,
    next_n: u64,
    claim: BusyGuard,
) -> tokio::task::JoinHandle<Result<crate::GeneralTurn, String>> {
    tokio::spawn(async move {
        let (text, images, reply) = match submission {
            Submission::Message(text, images) => (text, images, None),
            Submission::Decision(r) => (String::new(), Vec::new(), Some(r)),
        };
        let mut decision = reply.as_ref().map(|r| json!({"id":r.id,"action":r.action}));
        let image_count = images.len();
        let (tx, mut rx) = tokio::sync::mpsc::channel::<GeneralEvent>(64);
        let host_run = host.clone();
        let info_run = info.clone();
        let id_run = id.clone();
        let tx_run = tx.clone();
        drop(tx);
        let runner = tokio::spawn(async move {
            let mut first = Some((claim, reply));
            let mut next_text = text;
            let mut next_images = images;
            loop {
                let emitter_tx = tx_run.clone();
                let emitter = Arc::new(move |event: GeneralEvent| {
                    crate::workbench::forward_event(&emitter_tx, event);
                });
                let result = if let Some((claim, reply)) = first.take() {
                    match reply {
                        Some(r) => claim.resume_decision(r, emitter).await,
                        None => claim.send_message(&next_text, next_images, emitter).await,
                    }
                } else {
                    host_run
                        .send_message_with_images(&id_run, &next_text, next_images, emitter)
                        .await
                };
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
                        "images": images, "pictures": [], "at": now_secs(),
                    });
                    if let Some(resolved) = decision.take() {
                        user["decision"] = resolved;
                    }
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
                        "waiting_for_user" => "waiting_for_user",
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
                        "at": now_secs(),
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
                        "at": now_secs(),
                    }));
                }
            }
            for event in events {
                publish_event(&info, &id, event);
            }
        }
        // Admission failures (e.g. a missing key) can happen before a User event.
        let result = runner
            .await
            .unwrap_or_else(|error| Err(format!("Turn stopped: {error}")));
        if let Err(e) = &result
            && !reported_error
        {
            publish_event(
                &info,
                &id,
                json!({"type":"turn_end","status":"error","summary":e,"not_started":true}),
            );
        }
        if let Ok(state) = ui_state(&host, &id).await {
            publish_event(&info, &id, json!({"type": "idle", "state": state}));
        }
        result
    })
}

pub(super) async fn stream_events(
    host: &GeneralHost,
    info: &ServerInfo,
    id: &str,
    request: &Request,
    query: &str,
    stream: &mut TcpStream,
) -> Option<Vec<u8>> {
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
    None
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
}
