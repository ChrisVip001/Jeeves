//! Cassette replay and golden request snapshot tests at the real HTTP boundary.
use jeeves_kernel::{Action, Call, Exchange, Model, Observation, Reply, Request, Usage};
use jeeves_models::{Client, Provider, Reasoning};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

async fn next_request(stream: &mut tokio::net::TcpStream) -> (String, Value) {
    let mut buffer = vec![0u8; 65536];
    let mut data = Vec::new();
    loop {
        let read = stream.read(&mut buffer).await.unwrap_or(0);
        if read == 0 {
            break;
        }
        data.extend_from_slice(&buffer[..read]);
        if let Some(at) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&data[..at]).to_ascii_lowercase();
            let length = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .and_then(|value| value.trim().parse::<usize>().ok())
                .unwrap_or(0);
            if data.len() >= at + 4 + length {
                let head = String::from_utf8_lossy(&data[..at]).into_owned();
                let body =
                    serde_json::from_slice(&data[at + 4..at + 4 + length]).unwrap_or(Value::Null);
                return (head, body);
            }
        }
    }
    (String::new(), Value::Null)
}

fn response(status: u16, headers: &Value, body: &str) -> Vec<u8> {
    let reason = match status {
        200 => "OK",
        429 => "Too Many Requests",
        _ => "Error",
    };
    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    if let Some(extra) = headers.as_object() {
        for (name, value) in extra {
            head.push_str(&format!("{name}: {}\r\n", value.as_str().unwrap_or("")));
        }
    }
    head.push_str("\r\n");
    let mut bytes = head.into_bytes();
    bytes.extend_from_slice(body.as_bytes());
    bytes
}

fn matches(expected: &Value, actual: &Value) -> bool {
    match expected {
        Value::Object(expected) => expected
            .iter()
            .all(|(key, value)| matches(value, &actual[key])),
        Value::Array(expected) => {
            expected
                .iter()
                .zip(actual.as_array().unwrap_or(&Vec::new()))
                .all(|(a, b)| matches(a, b))
                && expected.len() == actual.as_array().map_or(0, Vec::len)
        }
        other => other == actual,
    }
}

async fn replay_server(cassette: &str, listener: TcpListener) {
    let cassette: Value = serde_json::from_str(cassette).unwrap();
    for exchange in cassette["exchanges"].as_array().unwrap() {
        let (mut stream, _) = listener.accept().await.unwrap();
        let (head, body) = next_request(&mut stream).await;
        let request_line = head.lines().next().unwrap_or("");
        assert!(
            request_line.contains(exchange["path"].as_str().unwrap()),
            "unexpected request line {request_line}"
        );
        for (key, expected) in exchange["expect"].as_object().into_iter().flatten() {
            assert!(
                matches(expected, &body[key]),
                "request field {key} did not match cassette: expected {expected}, got {}",
                body[key]
            );
        }
        let headers = exchange["headers"].as_object().cloned().unwrap_or_default();
        let headers = Value::Object(headers);
        let body = if let Some(chunks) = exchange["chunks"].as_array() {
            chunks
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("")
        } else {
            exchange["body"].as_str().unwrap_or("").to_owned()
        };
        let status = exchange["status"].as_u64().unwrap() as u16;
        stream
            .write_all(&response(status, &headers, &body))
            .await
            .unwrap();
    }
}

fn request<'a>(
    prompt: &'a str,
    history: &'a [Exchange<Value>],
    action: Option<&'a Action>,
) -> Request<'a, Value> {
    Request {
        prompt,
        history,
        action,
        images: &[],
    }
}

#[tokio::test]
async fn cassette_replays_rate_limit_then_thinking_signature_stream() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    // The Anthropic endpoint joins base with "/messages"; strip trailing slash.
    let base = base.trim_end_matches('/').to_owned();
    let cassette = include_str!("cassettes/anthropic_thinking_retry.json");
    let server = tokio::spawn(replay_server(cassette, listener));
    let mut client = Client::anonymous(Provider::Anthropic, "claude-sonnet-4")
        .unwrap()
        .with_api_base(&base)
        .unwrap()
        .with_instructions("system instructions")
        .with_output_limit(16_000)
        .with_reasoning(Reasoning::Medium)
        .with_retry_policy(1, 0, 1_000);
    let reply = client.complete(request("hello", &[], None)).await.unwrap();
    server.await.unwrap();
    assert_eq!(reply.text, "Hello");
    assert_eq!(reply.calls.len(), 1);
    assert_eq!(reply.calls[0].arguments["command"], "ls");
    assert_eq!(reply.state["content"][0]["type"], "thinking");
    assert_eq!(reply.state["content"][0]["signature"], "sig-abc");
    assert_eq!(reply.usage.input, Some(12));
    assert_eq!(reply.usage.cached, Some(5));
    assert_eq!(reply.usage.output, Some(5));
}

#[tokio::test]
async fn golden_anthropic_tool_turn_request_matches_snapshot() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let captured = Arc::new(tokio::sync::Mutex::new(Value::Null));
    let sink = captured.clone();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let (_, body) = next_request(&mut stream).await;
        *sink.lock().await = body;
        let sse = concat!(
            "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":2,\"output_tokens\":1}}}\n\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"ok\"}}\n\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":1}}\n\n",
            "data: {\"type\":\"message_stop\"}\n\n"
        );
        stream
            .write_all(&response(
                200,
                &json!({"content-type": "text/event-stream"}),
                sse,
            ))
            .await
            .unwrap();
    });
    let action = Action {
        name: "bash".into(),
        description: "run".into(),
        parameters: json!({"type": "object"}),
    };
    let history = vec![Exchange {
        reply: Reply {
            text: "checking".into(),
            calls: vec![Call {
                id: "c1".into(),
                name: "bash".into(),
                arguments: json!({"command": "ls"}),
            }],
            state: json!({"content": [
                {"type": "thinking", "thinking": "plan", "signature": "sig"},
                {"type": "text", "text": "checking"},
                {"type": "tool_use", "id": "c1", "name": "bash", "input": {"command": "ls"}}
            ]}),
            usage: Usage::default(),
        },
        observations: vec![Observation {
            id: "c1".into(),
            output: "file".into(),
        }],
    }];
    let mut client = Client::anonymous(Provider::Anthropic, "claude-sonnet-4")
        .unwrap()
        .with_api_base(&base)
        .unwrap()
        .with_instructions("system instructions")
        .with_output_limit(16_000)
        .with_reasoning(Reasoning::Medium);
    client
        .complete(request("hello", &history, Some(&action)))
        .await
        .unwrap();
    server.await.unwrap();
    let expected: Value =
        serde_json::from_str(include_str!("snapshots/anthropic_request.json")).unwrap();
    let actual = captured.lock().await.clone();
    assert_eq!(actual, expected);
}
