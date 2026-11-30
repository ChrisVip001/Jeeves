//! Lark WebSocket connection loop, heartbeat, watchdog, fragment admission and ACK.
use crate::channels::lark::LarkAdapter;
use crate::channels::lark::api::{DEFAULT_PING_MS, MIN_PING_MS};
use crate::channels::lark_proto::{
    LarkFrame, LarkFrameHeader, METHOD_CONTROL, METHOD_DATA, decode_frame, encode_frame,
    header_value,
};
use anyhow::{Result, bail};
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

const ACK_PAYLOAD: &[u8] = br#"{"code":200,"headers":{},"data":[]}"#;

pub fn idle_timeout_ms(ping_ms: u64) -> u64 {
    (ping_ms * 2 + 60_000).max(300_000)
}

pub fn build_ping(service: i32, seq_id: u64) -> LarkFrame {
    LarkFrame {
        seq_id,
        service,
        method: METHOD_CONTROL,
        headers: vec![LarkFrameHeader {
            key: "type".into(),
            value: "ping".into(),
        }],
        ..LarkFrame::default()
    }
}

pub fn build_ack(frame: &LarkFrame) -> LarkFrame {
    let mut ack = frame.clone();
    if !ack.headers.iter().any(|h| h.key == "biz_rt") {
        ack.headers.push(LarkFrameHeader {
            key: "biz_rt".into(),
            value: "0".into(),
        });
    }
    ack.payload = Some(ACK_PAYLOAD.to_vec());
    ack
}

pub fn ping_interval_of(frame: &LarkFrame) -> Option<u64> {
    let payload = frame.payload.as_ref()?;
    if payload.is_empty() {
        return None;
    }
    let parsed: Value = serde_json::from_slice(payload).ok()?;
    let sec = parsed.get("PingInterval")?.as_u64()?;
    let ms = sec * 1000;
    if ms >= MIN_PING_MS { Some(ms) } else { None }
}

pub async fn connect_once(adapter: &Arc<LarkAdapter>) -> Result<()> {
    let (url, service, mut ping_ms) = adapter.http.handshake().await?;
    adapter.service.store(service, Ordering::Relaxed);

    let (ws_stream, _) = tokio_tungstenite::connect_async(&url).await?;
    adapter.log("Long connection established; waiting for Feishu events");
    let (mut write, mut read) = ws_stream.split();
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Vec<u8>>();

    let writer = tokio::spawn(async move {
        while let Some(bytes) = out_rx.recv().await {
            if write.send(Message::Binary(bytes.into())).await.is_err() {
                break;
            }
        }
    });

    let mut ping_interval = tokio::time::interval(Duration::from_millis(
        ping_ms.max(DEFAULT_PING_MS.min(ping_ms)),
    ));
    let mut watchdog = tokio::time::interval(Duration::from_secs(10));
    let mut last_heard = Instant::now();
    let mut warned_non_binary = false;

    adapter.drain_inbox(None);
    let _ = out_tx.send(encode_frame(&build_ping(service, adapter.next_seq())));
    let mut stop_rx = adapter.stop_rx.clone();

    let outcome: Result<()> = loop {
        tokio::select! {
            _ = stop_rx.changed() => {
                if *stop_rx.borrow() {
                    break Ok(());
                }
            }
            _ = ping_interval.tick() => {
                adapter.drain_inbox(None);
                let _ = out_tx.send(encode_frame(&build_ping(service, adapter.next_seq())));
            }
            _ = watchdog.tick() => {
                let limit = Duration::from_millis(idle_timeout_ms(ping_ms));
                if last_heard.elapsed() >= limit {
                    break Err(anyhow::anyhow!(
                        "nothing arrived for {} s; treating it as dead",
                        limit.as_secs()
                    ));
                }
            }
            msg = read.next() => {
                let Some(msg) = msg else {
                    break Ok(());
                };
                match msg {
                    Ok(Message::Binary(bytes)) => {
                        last_heard = Instant::now();
                        let Ok(frame) = decode_frame(&bytes) else {
                            adapter.log("a frame could not be recognised; dropped");
                            continue;
                        };
                        if frame.method == METHOD_CONTROL {
                            if let Some(updated) = ping_interval_of(&frame)
                                && updated != ping_ms
                            {
                                adapter.log(&format!(
                                    "the server moved the heartbeat interval to {} s",
                                    updated / 1000
                                ));
                                ping_ms = updated;
                                ping_interval = tokio::time::interval(Duration::from_millis(ping_ms));
                            }
                            continue;
                        }
                        if frame.method != METHOD_DATA {
                            adapter.log(&format!("an unknown frame arrived (method={}); dropped", frame.method));
                            continue;
                        }
                        let kind = header_value(&frame, "type");
                        if kind != "event" && kind != "card" {
                            let _ = out_tx.send(encode_frame(&build_ack(&frame)));
                            adapter.log("non-event frame ignored");
                            continue;
                        }
                        let message_id = header_value(&frame, "message_id");
                        let sum = header_value(&frame, "sum").parse::<i64>().unwrap_or(1);
                        let seq = header_value(&frame, "seq").parse::<i64>().unwrap_or(0);
                        if sum < 1 || seq < 0 || seq >= sum || (sum > 1 && message_id.is_empty()) {
                            adapter.log("the fragmented frame does not add up; dropped");
                            continue;
                        }
                        let key = if !message_id.is_empty() {
                            message_id.to_string()
                        } else if !frame.log_id_new.is_empty() {
                            format!("log:{}:{}", frame.log_id_new, frame.seq_id)
                        } else {
                            format!("log:{}:{}", frame.log_id, frame.seq_id)
                        };
                        let payload = frame.payload.as_deref().unwrap_or(&[]);
                        if let Err(error) = adapter.inbox.admit(&key, sum, seq, payload).await {
                            adapter.log(&format!("event persistence failed, ACK withheld: {error}"));
                            continue;
                        }
                        let _ = out_tx.send(encode_frame(&build_ack(&frame)));
                        adapter.drain_inbox(Some(key));
                    }
                    Ok(Message::Close(_)) => break Ok(()),
                    Ok(Message::Ping(_)) | Ok(Message::Pong(_)) => {
                        last_heard = Instant::now();
                    }
                    Ok(_) => {
                        if !warned_non_binary {
                            warned_non_binary = true;
                            adapter.log("a frame that is not binary arrived; dropped");
                        }
                    }
                    Err(error) => {
                        bail!("the long connection socket reported an error: {error}");
                    }
                }
            }
        }
    };

    drop(out_tx);
    writer.abort();
    outcome
}
