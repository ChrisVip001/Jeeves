use jeeves::{GeneralEvent, GeneralHost, ProviderKind, ShellMode};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::thread;
use std::time::Duration;

fn assert_default_instructions(instructions: &Value) {
    let instructions = instructions.as_str().unwrap();
    let sections: Vec<_> = instructions
        .lines()
        .filter(|line| line.starts_with('<') && !line.starts_with("</"))
        .collect();
    assert_eq!(
        sections,
        [
            "<identity>",
            "<runtime>",
            "<authority>",
            "<delivery>",
            "<communication>"
        ]
    );
    let (_, communication) = instructions.rsplit_once("\n\n<communication>\n").unwrap();
    assert!(communication.contains("Give a one-sentence progress update"));
    assert!(communication.ends_with("</communication>"));
}

struct Fake {
    address: SocketAddr,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
    calls: Arc<AtomicUsize>,
    saw_queued: Arc<AtomicBool>,
}

impl Fake {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = stop.clone();
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_thread = calls.clone();
        let saw_queued = Arc::new(AtomicBool::new(false));
        let queued_thread = saw_queued.clone();
        let handle = thread::spawn(move || {
            while !stop_thread.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        let index = calls_thread.fetch_add(1, Ordering::Relaxed);
                        serve(&mut stream, &queued_thread, index);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            address,
            stop,
            handle: Some(handle),
            calls,
            saw_queued,
        }
    }
    fn base(&self) -> String {
        format!("http://{}", self.address)
    }
    fn calls(&self) -> usize {
        self.calls.load(Ordering::Relaxed)
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn serve(stream: &mut TcpStream, saw_queued: &Arc<AtomicBool>, index: usize) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut raw = Vec::new();
    let mut buffer = [0u8; 4096];
    let header_end = loop {
        let Ok(read) = stream.read(&mut buffer) else {
            return;
        };
        if read == 0 {
            return;
        }
        raw.extend_from_slice(&buffer[..read]);
        if let Some(at) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
            break at;
        }
    };
    let head = String::from_utf8_lossy(&raw[..header_end]).into_owned();
    let length = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    let body_start = header_end + 4;
    while raw.len() < body_start + length {
        let Ok(read) = stream.read(&mut buffer) else {
            return;
        };
        if read == 0 {
            break;
        }
        raw.extend_from_slice(&buffer[..read]);
    }
    let body: Value = serde_json::from_slice(&raw[body_start..raw.len().min(body_start + length)])
        .unwrap_or(Value::Null);
    let input = body["input"].as_array().cloned().unwrap_or_default();
    let queued_seen = input
        .iter()
        .any(|item| item["content"].as_str() == Some("queued instruction"));
    if queued_seen {
        saw_queued.store(true, Ordering::Relaxed);
    }
    let has_tool_result = input
        .iter()
        .any(|item| item["type"].as_str() == Some("function_call_output"));
    let text = input
        .iter()
        .rev()
        .find_map(|item| {
            (item["role"].as_str() == Some("user"))
                .then(|| item["content"].as_str().map(str::to_owned))
                .flatten()
        })
        .unwrap_or_default();
    if text == "after-limit" && has_tool_result {
        let summarized = body.to_string().contains("</summary>");
        assert_eq!(body.to_string().contains("input_image"), !summarized);
    }
    if text == "after-limit" && has_tool_result && !body.to_string().contains("</summary>") {
        let data = json!({"error":{"code":"context_length_exceeded"}}).to_string();
        write!(stream,"HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",data.len()).unwrap();
        return;
    }
    let summary_request = input.iter().any(|item| {
        item["content"]
            .as_str()
            .is_some_and(|text| text.contains("Summarize the earlier part of this conversation"))
    });
    let summary = "Goal: preserve session facts\nConstraints & Preferences: none\nProgress: compacted\nKey Decisions: keep current receipts\nNext Steps: continue\nCritical Context: after-limit facts";
    let chunks = if summary_request {
        vec![
            json!({"type":"response.output_text.delta","delta":summary}),
            json!({"type":"response.completed","response":{
                "status":"completed",
                "output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":summary}]}],
                "usage":{"input_tokens":5,"output_tokens":2}
            }}),
        ]
    } else if body["model"] == "deepseek-flash" {
        deepseek_batch(&body, index)
    } else if text == "broken-stream" || (text == "retry-stream" && index == 0) {
        vec![json!({"type":"response.output_text.delta","delta":"failed fragment"})]
    } else if text == "no-text" && has_tool_result {
        vec![
            json!({"type":"response.completed","response":{"status":"completed",
            "output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":""}]}],
            "usage":{"input_tokens":8,"output_tokens":1}}}),
        ]
    } else if text == "empty-stream" && index == 0 {
        vec![
            json!({"type":"response.completed","response":{"status":"completed","output":[],
            "usage":{"input_tokens":8,"output_tokens":1}}}),
        ]
    } else if has_tool_result {
        if text == "two-actions" {
            let outputs: Vec<_> = input
                .iter()
                .filter(|item| item["type"] == "function_call_output")
                .map(|item| (item["call_id"].as_str(), item["output"].as_str()))
                .collect();
            assert_eq!(
                outputs,
                [
                    (Some("one"), Some("exit 0\n")),
                    (Some("two"), Some("exit 0\n"))
                ]
            );
        }
        vec![
            json!({"type":"response.output_text.delta","delta":"Queued done."}),
            json!({"type":"response.completed","response":{
                "status":"completed",
                "output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Queued done."}]}],
                "usage":{"input_tokens":20,"output_tokens":4}
            }}),
        ]
    } else if text == "two-actions" {
        assert_eq!(body["tools"].as_array().unwrap().len(), 1);
        assert_eq!(body["tools"][0]["name"], "bash");
        assert_default_instructions(&body["instructions"]);
        vec![
            json!({"type":"response.completed","response":{"status":"completed",
            "output":[{"type":"function_call","call_id":"one","name":"bash","arguments":json!({"command":"echo one >> order"}).to_string()},
                      {"type":"function_call","call_id":"two","name":"bash","arguments":json!({"command":"echo two >> order"}).to_string()}],
            "usage":{"input_tokens":12,"output_tokens":3}}}),
        ]
    } else if text == "isolated"
        || text == "failed"
        || text == "no-text"
        || text == "first"
        || text.contains("after-limit")
        || text == "interrupt"
    {
        let command = match text.as_str() {
            "isolated" => {
                assert_eq!(body["tools"].as_array().unwrap().len(), 1);
                assert!(
                    body["instructions"]
                        .as_str()
                        .unwrap()
                        .contains("cannot use the network")
                );
                "printf ok > artifact && ! cat ../private && test -z \"$JEEVES_HOME$FAKE_TEST_KEY\""
            }
            "failed" => "exit 3",
            "first" => "echo queued > queued.txt; sleep 0.1",
            "interrupt" => "echo interrupted >> ran.txt; sleep 5",
            _ => "echo once >> ran.txt",
        };
        vec![
            json!({"type":"response.output_text.delta","delta":"Running."}),
            json!({"type":"response.completed","response":{
                "status":"completed",
                "output":[
                    {"type":"message","role":"assistant","content":[{"type":"output_text","text":"Running."}]},
                    {"type":"function_call","call_id":"call_q","name":"bash","arguments":json!({"command":command}).to_string()}
                ],
                "usage":{"input_tokens":12,"output_tokens":3}
            }}),
        ]
    } else {
        vec![
            json!({"type":"response.output_text.delta","delta":"Fresh."}),
            json!({"type":"response.completed","response":{
                "status":"completed",
                "output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Fresh."}]}],
                "usage":{"input_tokens":5,"output_tokens":2}
            }}),
        ]
    };
    let mut sse = String::new();
    for chunk in chunks {
        sse.push_str(&format!("data: {chunk}\n\n"));
    }
    if body["model"] == "deepseek-flash" {
        sse.push_str("data: [DONE]\n\n");
    }
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        sse.len(),
        sse
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

#[tokio::test(flavor = "multi_thread")]
async fn general_kernel_queue_rewind_and_rename() {
    let model = Fake::start();
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let project = temp.path().join("project");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&project).unwrap();
    let host = GeneralHost::open(&home).unwrap();
    host.save_key("TEST_KEY", "secret").unwrap();
    host.configure(|config| {
        config.provider = ProviderKind::Gpt;
        config.model = "gpt-test".to_owned();
        config.api_base = Some(model.base());
        config.api_key_env = Some("TEST_KEY".to_owned());
        config.reasoning = "medium".to_owned();
    })
    .unwrap();
    let view = host.create_session(&project, None).await.unwrap();
    let id = view.meta.id.clone();
    let events = Arc::new(Mutex::new(Vec::<GeneralEvent>::new()));
    let events_cb = events.clone();
    let host_cb = host.clone();
    let id_cb = id.clone();
    let emitter = Arc::new(move |event: GeneralEvent| {
        if matches!(event, GeneralEvent::ToolStart { .. }) {
            assert!(host_cb.enqueue_message(&id_cb, "queued instruction"));
        }
        events_cb.lock().unwrap().push(event);
    });
    let turn = host
        .send_message(&id, "first", emitter)
        .await
        .expect("turn completes");
    assert_eq!(turn.answer.as_deref(), Some("Queued done."));
    assert_eq!(model.calls(), 2);
    assert!(model.saw_queued.load(Ordering::Relaxed));
    assert_eq!(
        std::fs::read_to_string(project.join("queued.txt")).unwrap(),
        "queued\n"
    );
    let collected = events.lock().unwrap().clone();
    assert!(
        collected.iter().any(
            |event| matches!(event, GeneralEvent::User { text } if text == "queued instruction")
        )
    );
    assert!(
        collected
            .iter()
            .any(|event| matches!(event, GeneralEvent::ToolStart { .. }))
    );
    assert!(
        collected
            .iter()
            .any(|event| matches!(event, GeneralEvent::ToolEnd { ok: true, .. }))
    );

    // Rewind the message: transcript, kernel state and workspace snapshot restore.
    let rewound = host.rewind_session(&id).await.unwrap();
    assert!(rewound.transcript.is_empty(), "{:?}", rewound.transcript);
    assert!(!project.join("queued.txt").exists());
    let emitter = Arc::new(|_event: GeneralEvent| {});
    let fresh = host
        .send_message(&id, "after rewind", emitter)
        .await
        .unwrap();
    assert_eq!(fresh.answer.as_deref(), Some("Fresh."));

    let renamed = host.rename_session(&id, "Renamed session").await.unwrap();
    assert_eq!(renamed.meta.title, "Renamed session");
    let renamed = host.rename_session(&id, "Renamed session").await.unwrap();
    assert_eq!(renamed.meta.title, "Renamed session");
    assert!(host.rename_session(&id, "   ").await.is_err());

    // Lifecycle hooks receive events and run at session/bash/turn boundaries.
    let log = temp.path().join("hooks.log");
    let hook = |phase: &str| format!("cat >/dev/null; echo {phase} >> {}", log.to_string_lossy());
    std::fs::write(
        home.join("general").join("hooks.json"),
        json!({
            "on_session_start": hook("on_session_start"),
            "pre_bash": hook("pre_bash"),
            "post_bash": hook("post_bash"),
            "post_turn": hook("post_turn")
        })
        .to_string(),
    )
    .unwrap();
    let hook_view = host.create_session(&project, None).await.unwrap();
    let hook_events = Arc::new(Mutex::new(Vec::<GeneralEvent>::new()));
    let hook_cb = hook_events.clone();
    let emitter = Arc::new(move |event: GeneralEvent| {
        hook_cb.lock().unwrap().push(event);
    });
    let turn = host
        .send_message(&hook_view.meta.id, "first", emitter)
        .await
        .unwrap();
    assert!(turn.answer.is_some());
    let contents = std::fs::read_to_string(&log).unwrap();
    for phase in ["on_session_start", "pre_bash", "post_bash", "post_turn"] {
        assert!(contents.contains(phase), "{contents}");
    }
}

fn fake_session(model: &Fake, home: &std::path::Path) -> GeneralHost {
    let host = GeneralHost::open(home).unwrap();
    host.save_key("FAKE_TEST_KEY", "fixture").unwrap();
    host.configure(|config| {
        config.provider = ProviderKind::Gpt;
        config.model = "gpt-test".to_owned();
        config.api_base = Some(model.base());
        config.api_key_env = Some("FAKE_TEST_KEY".into());
    })
    .unwrap();
    host
}

#[tokio::test]
async fn context_limit_retains_current_receipts_without_replaying_shell() {
    let tmp = tempfile::tempdir().unwrap();
    let model = Fake::start();
    let host = fake_session(&model, &tmp.path().join("home"));
    let cwd = tmp.path().join("work");
    std::fs::create_dir(&cwd).unwrap();
    let id = host.create_session(&cwd, None).await.unwrap().meta.id;
    let attachment = format!(
        "data:image/png;base64,iVBORw0KGgoA{}",
        "A".repeat(24 * 1024)
    );
    host.send_message_with_images(&id, "history", vec![attachment], Arc::new(|_| {}))
        .await
        .unwrap();
    let turn = host
        .send_message(&id, "after-limit", Arc::new(|_| {}))
        .await
        .unwrap();
    assert_eq!(turn.answer.as_deref(), Some("Queued done."));
    assert_eq!(
        std::fs::read_to_string(cwd.join("ran.txt")).unwrap(),
        "once\n"
    );
    assert!(
        turn.session
            .transcript
            .iter()
            .any(|e| matches!(e, jeeves::TranscriptEntry::Compaction { .. }))
    );
    assert_eq!(turn.session.meta.model_calls, model.calls() as u64);
    assert_eq!(turn.input_tokens, 37);
    assert_eq!(turn.output_tokens, 9);
    let ctx = host.context(&id).await.unwrap();
    assert_eq!(ctx["usage_details"]["compaction"]["input"], 5);
    assert_eq!(ctx["usage_details"]["missing_usage"], 1);
    // The branch preceding compaction must retain its original image, but
    // must not inherit the source's request totals or later tool effects.
    let branch = host.branch_at(&id, 0).await.unwrap();
    let path = host
        .general_dir()
        .join("sessions")
        .join(&branch.meta.id)
        .join("session.json");
    let state: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(state["prompt_images"].as_array().unwrap().len(), 1);
    assert!(
        state["prompt_images"][0]
            .as_str()
            .unwrap()
            .starts_with("jeeves-image:")
    );
    let host = GeneralHost::open(tmp.path().join("home")).unwrap();
    assert_eq!(state["prompt"], "history");
    assert_eq!(state["usage_details"]["compaction"]["calls"], 0);
    assert!(!state.to_string().contains("ran.txt"));
    host.rewind_to(&branch.meta.id, Some(0), "conversation", false)
        .await
        .unwrap();
    assert!(
        host.session(&branch.meta.id)
            .await
            .unwrap()
            .transcript
            .is_empty()
    );
    assert_eq!(
        std::fs::read_to_string(cwd.join("ran.txt")).unwrap(),
        "once\n"
    );
}

#[tokio::test]
async fn cancellation_on_a_receipt_stops_before_another_effect_or_request() {
    for stop in ["one", "two"] {
        let tmp = tempfile::tempdir().unwrap();
        let model = Fake::start();
        let home = tmp.path().join("home");
        let host = fake_session(&model, &home);
        let cwd = tmp.path().join("work");
        std::fs::create_dir(&cwd).unwrap();
        let id = host.create_session(&cwd, None).await.unwrap().meta.id;
        let signal = host.clone();
        let target = id.clone();
        let result = host
            .send_message(
                &id,
                "two-actions",
                Arc::new(move |event| {
                    if matches!(event, GeneralEvent::ToolEnd { ref id, .. } if id == stop) {
                        assert!(signal.interrupt(&target));
                    }
                }),
            )
            .await;
        assert_eq!(model.calls(), 1);
        let reopened = GeneralHost::open(&home).unwrap();
        let evidence = reopened.evidence(&id).await.unwrap()["evidence"].clone();
        assert_eq!(evidence["failed"], 0);
        assert_eq!(evidence["unconfirmed"], 0);
        if stop == "one" {
            assert!(result.unwrap_err().contains("interrupted"));
            assert_eq!(evidence["commands"], 1);
            assert_eq!(evidence["verification"], "unknown");
            assert!(
                reopened
                    .send_message(&id, "continue", Arc::new(|_| {}))
                    .await
                    .is_err()
            );
            assert_eq!(std::fs::read_to_string(cwd.join("order")).unwrap(), "one\n");
        } else {
            let turn = result.unwrap();
            assert_eq!(turn.status, "cancelled");
            assert_eq!(turn.model_calls, 1);
            assert_eq!(evidence["commands"], 2);
            assert_eq!(
                std::fs::read_to_string(cwd.join("order")).unwrap(),
                "one\ntwo\n"
            );
        }
        assert_eq!(model.calls(), 1);
    }
}

#[tokio::test]
async fn uncertain_interrupt_requires_review_across_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let model = Fake::start();
    let home = tmp.path().join("home");
    let host = fake_session(&model, &home);
    let cwd = tmp.path().join("work");
    std::fs::create_dir(&cwd).unwrap();
    let id = host.create_session(&cwd, None).await.unwrap().meta.id;
    let signal = host.clone();
    let target = id.clone();
    let result = host
        .send_message(
            &id,
            "interrupt",
            Arc::new(move |event| {
                if matches!(event, GeneralEvent::ToolStart { .. }) {
                    assert!(signal.interrupt(&target));
                }
            }),
        )
        .await;
    assert!(result.unwrap_err().contains("interrupted"));
    assert!(
        !cwd.join("ran.txt").exists(),
        "cancelled intent must not start a process"
    );
    let reopened = GeneralHost::open(&home).unwrap();
    let calls = model.calls();
    let evidence = reopened.changes(&id).await.unwrap()["evidence"].clone();
    assert_eq!(evidence["unconfirmed"], 1);
    assert_eq!(evidence["verification"], "unknown");
    assert!(
        reopened
            .run_shell_command(&id, "touch replay", false)
            .await
            .is_err()
    );
    assert!(!cwd.join("replay").exists());
    assert!(
        reopened
            .send_message(&id, "resume", Arc::new(|_| {}))
            .await
            .is_err()
    );
    assert_eq!(model.calls(), calls);
    reopened
        .context_action(&id, &json!({"action":"reset"}))
        .await
        .unwrap();
    reopened
        .send_message(&id, "fresh", Arc::new(|_| {}))
        .await
        .unwrap();
}

#[tokio::test]
async fn removed_key_is_not_reused_by_a_running_or_reopened_session() {
    let tmp = tempfile::tempdir().unwrap();
    let model = Fake::start();
    let home = tmp.path().join("home");
    let host = fake_session(&model, &home);
    let cwd = tmp.path().join("work");
    std::fs::create_dir(&cwd).unwrap();
    let id = host.create_session(&cwd, None).await.unwrap().meta.id;
    host.send_message(&id, "fresh", Arc::new(|_| {}))
        .await
        .unwrap();
    let other = GeneralHost::open(&home).unwrap();
    assert!(other.remove_key("FAKE_TEST_KEY").unwrap());
    for client in [host, GeneralHost::open(&home).unwrap()] {
        let error = client
            .send_message(&id, "another", Arc::new(|_| {}))
            .await
            .unwrap_err();
        assert!(error.contains("No API key"));
    }
    assert_eq!(model.calls(), 1);
}

#[tokio::test]
async fn historical_usage_is_not_charged_again_on_resume_or_fork() {
    let tmp = tempfile::tempdir().unwrap();
    let model = Fake::start();
    let home = tmp.path().join("home");
    let host = fake_session(&model, &home);
    let cwd = tmp.path().join("work");
    std::fs::create_dir(&cwd).unwrap();
    let id = host.create_session(&cwd, None).await.unwrap().meta.id;
    for n in 1..=3 {
        let host = GeneralHost::open(&home).unwrap();
        let turn = host
            .send_message(&id, "history", Arc::new(|_| {}))
            .await
            .unwrap();
        assert_eq!(
            (turn.model_calls, turn.input_tokens, turn.output_tokens),
            (1, 5, 2)
        );
        let meta = turn.session.meta;
        assert_eq!(
            (meta.model_calls, meta.input_tokens, meta.output_tokens),
            (n, 5 * n, 2 * n)
        );
    }
    let reopened = GeneralHost::open(&home).unwrap();
    let fork = reopened.fork_session(&id).await.unwrap();
    let fork_turn = reopened
        .send_message(&fork.meta.id, "next", Arc::new(|_| {}))
        .await
        .unwrap();
    assert_eq!(fork_turn.model_calls, 1);
    assert_eq!(fork_turn.session.meta.model_calls, 1);
    let branch = reopened.branch_at(&id, 0).await.unwrap();
    assert_eq!(branch.meta.model_calls, 0);
    assert_eq!(branch.meta.input_tokens, 0);
    assert_eq!(branch.meta.cost_usd, 0.0);
    assert_eq!(branch.transcript.len(), 2);
    let totals = reopened.list_sessions().await.unwrap();
    assert_eq!(
        totals.iter().map(|s| s.model_calls).sum::<u64>(),
        model.calls() as u64
    );
    assert_eq!(totals.iter().map(|s| s.input_tokens).sum::<u64>(), 20);
    assert_eq!(model.calls(), 4);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_one_turn_owns_a_session_and_a_workspace() {
    let tmp = tempfile::tempdir().unwrap();
    let model = Fake::start();
    let home = tmp.path().join("home");
    let host = fake_session(&model, &home);
    let other = GeneralHost::open(&home).unwrap();
    let cwd = tmp.path().join("work");
    std::fs::create_dir(&cwd).unwrap();
    let id = host.create_session(&cwd, None).await.unwrap().meta.id;
    let other_id = other.create_session(&cwd, None).await.unwrap().meta.id;
    let worker = host.clone();
    let sid = id.clone();
    let ready = Arc::new(tokio::sync::Notify::new());
    let signal = ready.clone();
    let task = tokio::spawn(async move {
        worker
            .send_message(
                &sid,
                "interrupt",
                Arc::new(move |event| {
                    if matches!(event, GeneralEvent::ToolStart { .. }) {
                        signal.notify_one();
                    }
                }),
            )
            .await
    });
    tokio::time::timeout(Duration::from_secs(10), ready.notified())
        .await
        .unwrap();
    assert!(
        host.send_message(&id, "race", Arc::new(|_| {}))
            .await
            .is_err()
    );
    assert!(
        other
            .send_message(&id, "race", Arc::new(|_| {}))
            .await
            .is_err()
    );
    assert!(
        other
            .send_message(&other_id, "race", Arc::new(|_| {}))
            .await
            .is_err()
    );
    for session in [&id, &other_id] {
        assert!(
            other
                .run_shell_command(session, "touch must-not-run", true)
                .await
                .is_err()
        );
        assert!(!cwd.join("must-not-run").exists());
    }
    assert!(host.is_busy(&id));
    assert!(host.interrupt(&id));
    assert!(task.await.unwrap().is_err());
    assert!(!host.is_busy(&id));
    assert_eq!(model.calls(), 1);
}

#[test]
fn corrupt_preferences_auth_and_config_are_not_overwritten() {
    let tmp = tempfile::tempdir().unwrap();
    let host = GeneralHost::open(tmp.path()).unwrap();
    for name in [
        "auth.json",
        "settings.json",
        "workspace.json",
        "config.json",
    ] {
        std::fs::write(host.general_dir().join(name), "{broken").unwrap();
    }
    assert!(host.save_key("TEST", "test").is_err());
    assert!(host.update_workspace_prefs(|_| {}).is_err());
    assert!(
        host.save_setting("show_thinking", Some(&json!("off")))
            .is_err()
    );
    assert!(host.configure(|c| c.model = "new".into()).is_err());
    for name in [
        "auth.json",
        "settings.json",
        "workspace.json",
        "config.json",
    ] {
        assert_eq!(
            std::fs::read_to_string(host.general_dir().join(name)).unwrap(),
            "{broken"
        );
    }
}

#[tokio::test]
async fn broken_config_never_switches_provider_and_explicit_repair_keeps_original() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let cwd = tmp.path().join("work");
    std::fs::create_dir(&cwd).unwrap();
    let model = Fake::start();
    let host = fake_session(&model, &home);
    let id = host.create_session(&cwd, None).await.unwrap().meta.id;
    let path = host.general_dir().join("config.json");
    assert!(host.repair_config().is_err());
    let original = b"{broken config\xff";
    std::fs::write(&path, original).unwrap();
    let host = GeneralHost::open(&home).unwrap();
    assert!(host.config_problem().is_some());
    let err = host
        .send_message(&id, "fresh", Arc::new(|_| {}))
        .await
        .unwrap_err();
    assert!(err.contains("config.json"));
    assert_eq!(model.calls(), 0);
    let backup = host.repair_config().unwrap();
    assert_eq!(std::fs::read(backup).unwrap(), original);
    assert!(host.config_problem().is_none());
    assert!(host.repair_config().is_err());
    host.send_message(&id, "fresh", Arc::new(|_| {}))
        .await
        .unwrap();
    assert_eq!(model.calls(), 1);
    std::fs::rename(&path, host.general_dir().join("config.saved")).unwrap();
    assert!(host.config_problem().is_some());
    assert!(host.repair_config().is_err());
    assert!(!path.exists());
}

#[test]
fn concurrent_preference_updates_do_not_lose_other_keys() {
    let tmp = tempfile::tempdir().unwrap();
    let host = GeneralHost::open(tmp.path()).unwrap();
    let tasks: Vec<_> = (0..10)
        .map(|i| {
            let other = GeneralHost::open(tmp.path()).unwrap();
            std::thread::spawn(move || {
                other
                    .update_workspace_prefs(|prefs| prefs.pinned.push(i.to_string()))
                    .unwrap()
            })
        })
        .collect();
    for task in tasks {
        task.join().unwrap();
    }
    assert_eq!(host.workspace_prefs().pinned.len(), 10);
}

#[tokio::test]
async fn retry_discards_partial_stream_and_counts_each_attempt_once() {
    for scenario in ["retry-stream", "broken-stream", "empty-stream"] {
        let tmp = tempfile::tempdir().unwrap();
        let model = Fake::start();
        let home = tmp.path().join("home");
        let host = fake_session(&model, &home);
        let cwd = tmp.path().join("work");
        std::fs::create_dir(&cwd).unwrap();
        let id = host.create_session(&cwd, None).await.unwrap().meta.id;
        let visible = Arc::new(Mutex::new(String::new()));
        let view = visible.clone();
        let result = host
            .send_message(
                &id,
                scenario,
                Arc::new(move |event| match event {
                    GeneralEvent::TextDelta { delta } => view.lock().unwrap().push_str(&delta),
                    GeneralEvent::StreamReset => view.lock().unwrap().clear(),
                    _ => {}
                }),
            )
            .await;
        let expected = if scenario == "broken-stream" {
            ""
        } else {
            "Fresh."
        };
        assert_eq!(*visible.lock().unwrap(), expected, "{scenario} {result:?}");
        let saved = GeneralHost::open(&home)
            .unwrap()
            .session(&id)
            .await
            .unwrap();
        let transcript = serde_json::to_string(&saved.transcript).unwrap();
        assert!(!transcript.contains("failed fragment"));
        assert_eq!(
            transcript.matches("Fresh.").count(),
            usize::from(!expected.is_empty())
        );
        let ctx = host.context(&id).await.unwrap();
        let details = &ctx["usage_details"];
        assert_eq!(saved.meta.model_calls, model.calls() as u64);
        assert_eq!(details["retries"]["calls"], model.calls() - 1);
        if scenario == "broken-stream" {
            assert!(result.is_err());
            assert_eq!(details["missing_usage"], 3);
        } else {
            let turn = result.unwrap();
            let empty = scenario == "empty-stream";
            assert_eq!(turn.input_tokens, if empty { 13 } else { 5 });
            assert_eq!(turn.output_tokens, if empty { 3 } else { 2 });
            assert_eq!(details["missing_usage"], u64::from(!empty));
        }
    }
}

// Use synthetic state markers to check the actual streamed request sequence.
fn deepseek_batch(body: &Value, index: usize) -> Vec<Value> {
    assert_eq!(body["tools"].as_array().unwrap().len(), 1);
    assert_eq!(body["tools"][0]["function"]["name"], "bash");
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(messages[0]["role"], "system");
    assert_default_instructions(&messages[0]["content"]);
    assert_eq!(messages[1], json!({"role":"user","content":"large-batch"}));
    let prior: Vec<_> = messages
        .iter()
        .filter(|m| m["role"] == "assistant")
        .collect();
    assert_eq!(prior.len(), index);
    for (n, message) in prior.iter().enumerate() {
        assert_eq!(message["reasoning_content"], format!("state-{n}"));
    }
    let results: Vec<_> = messages.iter().filter(|m| m["role"] == "tool").collect();
    if index > 0 {
        assert_eq!(results.len(), index + 1);
        for (item, id, status, marker) in [
            (results[0], "a", "exit 0", "MIDDLE-A"),
            (results[1], "b", "exit 3", "MIDDLE-B"),
        ] {
            assert_eq!(item["tool_call_id"], id);
            let output = item["content"].as_str().unwrap();
            assert!(output.starts_with(status));
            assert!(
                output.contains(marker),
                "the context has room for the original receipt"
            );
            if index == 7 {
                let log = output
                    .lines()
                    .nth(1)
                    .unwrap()
                    .strip_prefix("full log: ")
                    .unwrap();
                assert!(output.len() > 16_000);
                assert!(log.starts_with("$JEEVES_OUTPUTS/cmd-") && log.ends_with(".log"));
            }
        }
    }
    let call = |i: usize, id: &str, cmd: &str| {
        json!({"type":"function","index":i,"id":id,"function":{
            "name":"bash","arguments":json!({"command":cmd}).to_string()}})
    };
    let mut delta = json!({"role":"assistant", "reasoning_content":format!("state-{index}")});
    let finish = if index == 7 {
        assert!(
            results[7]["content"]
                .as_str()
                .unwrap()
                .contains("verification result")
        );
        delta["content"] = "Verified.".into();
        "stop"
    } else {
        delta["tool_calls"] = if index == 0 {
            json!([
                call(0, "a", "printf '%8500sMIDDLE-A%8500s' a b"),
                call(1, "b", "printf '%8500sMIDDLE-B%8500s' a b; exit 3")
            ])
        } else {
            json!([call(
                0,
                &format!("check-{index}"),
                "printf 'verification result'"
            )])
        };
        "tool_calls"
    };
    let mut chunks = Vec::new();
    if index == 0 {
        // Two streamed calls can finish in the opposite order to their indices.
        let calls = delta["tool_calls"].as_array_mut().unwrap();
        let mut tails = Vec::new();
        for item in calls.iter_mut() {
            let raw = item["function"]["arguments"].as_str().unwrap().to_owned();
            item["function"]["arguments"] = raw[..8].into();
            tails.push(json!({"index":item["index"], "function":{"arguments":&raw[8..]}}));
        }
        tails.reverse();
        chunks.push(json!({"choices":[{"delta":delta,"finish_reason":null}]}));
        delta = json!({"tool_calls":tails});
    }
    chunks.push(json!({"choices":[{"delta":delta,"finish_reason":null}]}));
    chunks.push(json!({"choices":[{"delta":{},"finish_reason":finish}],
        "usage":{"prompt_tokens":10,"completion_tokens":1}}));
    chunks
}

#[tokio::test]
async fn deepseek_keeps_complete_receipts_and_native_state_with_room() {
    let tmp = tempfile::tempdir().unwrap();
    let model = Fake::start();
    let host = fake_session(&model, &tmp.path().join("home"));
    host.configure(|config| {
        config.provider = ProviderKind::DeepSeek;
        config.model = "deepseek-flash".into();
    })
    .unwrap();
    let cwd = tmp.path().join("work");
    std::fs::create_dir(&cwd).unwrap();
    let id = host.create_session(&cwd, None).await.unwrap().meta.id;
    let turn = host
        .send_message(&id, "large-batch", Arc::new(|_| {}))
        .await
        .unwrap();
    assert_eq!(turn.answer.as_deref(), Some("Verified."));
    assert_eq!(model.calls(), 8);
    for marker in ["MIDDLE-A", "MIDDLE-B"] {
        assert!(turn.session.transcript.iter().any(|entry| {
            matches!(entry, jeeves::TranscriptEntry::Tool { output, .. } if output.contains(marker)
                && output.lines().find_map(|line| line.strip_prefix("full log: $JEEVES_OUTPUTS/"))
                    .is_some_and(|name| {
                        let log = tmp.path().join("home/general/sessions").join(&id).join("outputs").join(name);
                        std::fs::read_to_string(log).unwrap().contains(marker)
                    }))
        }));
    }
}

#[tokio::test]
async fn one_bash_schema_accepts_multiple_calls_in_one_decision() {
    let tmp = tempfile::tempdir().unwrap();
    let model = Fake::start();
    let host = fake_session(&model, &tmp.path().join("home"));
    let cwd = tmp.path().join("work");
    std::fs::create_dir(&cwd).unwrap();
    let id = host.create_session(&cwd, None).await.unwrap().meta.id;
    let turn = host
        .send_message(&id, "two-actions", Arc::new(|_| {}))
        .await
        .unwrap();
    assert_eq!(turn.model_calls, 2);
    assert_eq!(turn.answer.as_deref(), Some("Queued done."));
    assert_eq!(turn.evidence.files_changed, Some(1));
    assert_eq!(turn.evidence.commands, 2);
    assert_eq!(
        std::fs::read_to_string(cwd.join("order")).unwrap(),
        "one\ntwo\n"
    );
    assert_eq!(
        turn.session
            .transcript
            .iter()
            .filter(|e| matches!(e, jeeves::TranscriptEntry::Tool { .. }))
            .count(),
        2
    );
}

#[tokio::test]
async fn an_answer_is_not_a_check_and_a_check_is_bound_to_its_snapshot() {
    let tmp = tempfile::tempdir().unwrap();
    let model = Fake::start();
    let home = tmp.path().join("home");
    let host = fake_session(&model, &home);
    let cwd = tmp.path().join("work");
    std::fs::create_dir(&cwd).unwrap();
    let id = host.create_session(&cwd, None).await.unwrap().meta.id;
    let turn = host
        .send_message(&id, "failed", Arc::new(|_| {}))
        .await
        .unwrap();
    assert_eq!(turn.status, "completed");
    assert_eq!(turn.evidence.commands, 1);
    assert_eq!(turn.evidence.failed, 1);
    assert_eq!(turn.evidence.files_changed, Some(0));
    let changes = host.changes(&id).await.unwrap();
    assert_eq!(changes["evidence"]["verification"], "not_run");
    let revision = changes["revision"].as_str().unwrap();
    let stale = format!("{}:wrong", changes["n"]);
    assert!(host.verify(&id, &stale, "touch unwanted").await.is_err());
    assert!(!cwd.join("unwanted").exists());
    assert_eq!(
        host.verify(&id, revision, "false").await.unwrap()["verification"],
        "failed"
    );
    let result = host
        .verify(&id, revision, "test ! -e unwanted")
        .await
        .unwrap();
    assert_eq!(result["verification"], "passed");
    assert_eq!(result["shared"], false);
    let host = GeneralHost::open(&home).unwrap();
    assert_eq!(
        host.changes(&id).await.unwrap()["evidence"]["verification"],
        "passed"
    );
    std::fs::write(cwd.join("external"), "changed").unwrap();
    assert_eq!(
        host.changes(&id).await.unwrap()["evidence"]["verification"],
        "stale"
    );
    assert!(host.verify(&id, revision, "touch unwanted").await.is_err());
    assert!(!cwd.join("unwanted").exists());
    let turn = host
        .send_message(&id, "next", Arc::new(|_| {}))
        .await
        .unwrap();
    assert_eq!(turn.evidence.commands, 0);
    assert!(turn.evidence.check.is_none());
    let latest = host.evidence(&id).await.unwrap();
    assert!(latest.get("patch").is_none());
    assert!(host.verify(&id, revision, "touch unwanted").await.is_err());
    assert!(!cwd.join("unwanted").exists());
    assert_eq!(
        host.verify(&id, latest["revision"].as_str().unwrap(), "touch changed")
            .await
            .unwrap()["verification"],
        "stale"
    );
    assert_eq!(model.calls(), 3);
}

#[tokio::test]
async fn no_text_and_lost_snapshots_do_not_claim_success() {
    let tmp = tempfile::tempdir().unwrap();
    let model = Fake::start();
    let home = tmp.path().join("home");
    let host = fake_session(&model, &home);
    let cwd = tmp.path().join("work");
    std::fs::create_dir(&cwd).unwrap();
    let id = host.create_session(&cwd, None).await.unwrap().meta.id;
    let turn = host
        .send_message(&id, "no-text", Arc::new(|_| {}))
        .await
        .unwrap();
    assert_eq!(turn.status, "no_text");
    assert_eq!(turn.evidence.response, "no_text");
    let changes = host.evidence(&id).await.unwrap();
    assert_eq!(changes["evidence"]["verification"], "not_run");
    let revision = changes["revision"].as_str().unwrap();
    assert_eq!(
        host.verify(&id, revision, "test -s ran.txt").await.unwrap()["verification"],
        "passed"
    );
    std::fs::rename(
        home.join("general/snapshots"),
        tmp.path().join("disconnected"),
    )
    .unwrap();
    let changes = host.changes(&id).await.unwrap();
    assert_eq!(changes["evidence"]["verification"], "unknown");
    assert_eq!(changes["can_undo"], false);
    assert!(changes["revision"].is_null());
    assert!(changes["off"].is_string());
    assert!(host.verify(&id, revision, "touch unwanted").await.is_err());
    assert!(!cwd.join("unwanted").exists());
    // Only the empty response is retried. The successful command runs once.
    assert_eq!(model.calls(), 4);
    assert_eq!(
        std::fs::read_to_string(cwd.join("ran.txt")).unwrap(),
        "once\n"
    );
}

#[tokio::test]
async fn isolated_shell_never_downgrades_or_runs_native_hooks() {
    use std::fs;
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let cwd = tmp.path().join("repo");
    fs::create_dir(&cwd).unwrap();
    let model = Fake::start();
    let host = fake_session(&model, &home);
    fs::write(
        home.join("general/hooks.json"),
        json!({
            "on_session_start":"touch fired", "pre_bash":"touch fired",
            "post_bash":"touch fired", "post_turn":"touch fired"
        })
        .to_string(),
    )
    .unwrap();
    assert!(
        host.create_session_with_shell(&home, None, ShellMode::Isolated)
            .await
            .is_err()
    );
    let session = host
        .create_session_with_shell(&cwd, None, ShellMode::Isolated)
        .await;
    if !GeneralHost::isolation_available() {
        assert!(session.is_err());
        assert!(!cwd.join("fired").exists());
        return;
    }
    let id = session.unwrap().meta.id;
    fs::write(tmp.path().join("private"), "synthetic-private").unwrap();
    std::os::unix::fs::symlink("../private", cwd.join("link")).unwrap();
    fs::create_dir(cwd.join(".git")).unwrap();
    fs::write(cwd.join(".git/marker"), "keep").unwrap();
    let turn = host
        .send_message(&id, "isolated", Arc::new(|_| {}))
        .await
        .unwrap();
    assert_eq!(turn.evidence.commands, 1, "{:?}", turn.session.transcript);
    assert_eq!(turn.evidence.failed, 0, "{:?}", turn.session.transcript);
    assert_eq!(fs::read_to_string(cwd.join("artifact")).unwrap(), "ok");
    assert!(!cwd.join("fired").exists());
    let host = GeneralHost::open(&home).unwrap();
    let fork = host.fork_session(&id).await.unwrap().meta;
    assert_eq!(fork.shell, ShellMode::Isolated);
    assert!(host.relocate_session(&id, tmp.path()).await.is_err());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let network = format!("/usr/bin/nc -z -w 1 127.0.0.1 {port}");
    let native = host.run_shell(&cwd, &network).await.unwrap();
    assert!(!native.starts_with("exit"), "{native}");
    listener.accept().unwrap();
    let result = host
        .run_shell_command(
            &fork.id,
            &format!(
                r#"
        test -z "$JEEVES_HOME$FAKE_TEST_KEY" || exit 2
        echo temp > "$TMPDIR/probe" || exit 3
        test "$(cat artifact)" = ok || exit 4
        if cat link; then exit 5; fi
        if echo leak > ../leak; then exit 6; fi
        if echo leak > link; then exit 7; fi
        if echo leak > .git/marker; then exit 8; fi
        if echo leak > "$JEEVES_OUTPUTS/leak"; then exit 9; fi
        if {network}; then exit 10; fi
        if cat ../home/general/auth.json; then exit 11; fi
        echo finished
    "#
            ),
            false,
        )
        .await
        .unwrap();
    assert_eq!(result["rc"], 0, "{result}");
    assert!(result["output"].as_str().unwrap().contains("finished"));
    assert!(
        !result["output"]
            .as_str()
            .unwrap()
            .contains("synthetic-private")
    );
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert_eq!(
        fs::read_to_string(tmp.path().join("private")).unwrap(),
        "synthetic-private"
    );
    assert_eq!(fs::read_to_string(cwd.join(".git/marker")).unwrap(), "keep");
    assert!(!tmp.path().join("leak").exists());
    let changes = host.changes(&id).await.unwrap();
    let check = host
        .verify(
            &id,
            changes["revision"].as_str().unwrap(),
            "cat artifact && ! cat link && cat \"$JEEVES_OUTPUTS\"/*.log",
        )
        .await
        .unwrap();
    assert_eq!(check["verification"], "passed", "{check}");
    assert!(
        !check["output"]
            .as_str()
            .unwrap()
            .contains("synthetic-private")
    );
}

#[test]
fn shell_futures_do_not_embed_pipe_buffers() {
    let tmp = tempfile::tempdir().unwrap();
    let host = GeneralHost::open(tmp.path()).unwrap();
    // A single pair of inlined 8 KiB buffers used to inflate each parent
    // async state and exhaust the test thread stack in a multi-action turn.
    for size in [
        std::mem::size_of_val(&host.send_message("", "", Arc::new(|_| {}))),
        std::mem::size_of_val(&host.verify("", "", "")),
        std::mem::size_of_val(&host.create_session(tmp.path(), None)),
    ] {
        assert!(size < 16 * 1024, "large shell future: {size} bytes");
    }
}

#[tokio::test]
async fn session_cost_budget_stops_new_requests_and_unknown_cost_fails_closed() {
    // Before the first request there is no prior spend, so the first request
    // is admitted; a second request in the same turn is refused once the
    // first answered cost already exceeds the limit.
    let tmp = tempfile::tempdir().unwrap();
    let model = Fake::start();
    let host = fake_session(&model, &tmp.path().join("home"));
    host.configure(|config| config.model = "gpt-6.2-sol".into())
        .unwrap();
    let cwd = tmp.path().join("work");
    std::fs::create_dir(&cwd).unwrap();
    let id = host.create_session(&cwd, None).await.unwrap().meta.id;
    host.set_max_cost(&id, Some(0.000001)).await.unwrap();
    let err = host
        .send_message(&id, "first", Arc::new(|_| {}))
        .await
        .unwrap_err();
    assert!(
        err.contains("budget_stopped") && err.contains("cost limit"),
        "{err}"
    );
    assert_eq!(model.calls(), 1);

    let tmp = tempfile::tempdir().unwrap();
    let model = Fake::start();
    let host = fake_session(&model, &tmp.path().join("home"));
    host.configure(|config| config.model = "gpt-6.2-sol".into())
        .unwrap();
    let cwd = tmp.path().join("work");
    std::fs::create_dir(&cwd).unwrap();
    let id = host.create_session(&cwd, None).await.unwrap().meta.id;
    host.send_message(&id, "first", Arc::new(|_| {}))
        .await
        .unwrap();
    assert_eq!(model.calls(), 2);
    let saved = host.session(&id).await.unwrap();
    assert!(saved.meta.cost_known && saved.meta.cost_usd > 0.000001);
    host.set_max_cost(&id, Some(0.000001)).await.unwrap();
    let err = host
        .send_message(&id, "second", Arc::new(|_| {}))
        .await
        .unwrap_err();
    assert!(
        err.contains("budget_stopped") && err.contains("cost limit"),
        "{err}"
    );
    assert_eq!(model.calls(), 2);

    // An unpriced model is never treated as zero cost once a request ran.
    let tmp = tempfile::tempdir().unwrap();
    let unpriced = Fake::start();
    let host = fake_session(&unpriced, &tmp.path().join("home"));
    let cwd = tmp.path().join("work");
    std::fs::create_dir(&cwd).unwrap();
    let id = host.create_session(&cwd, None).await.unwrap().meta.id;
    host.send_message(&id, "first", Arc::new(|_| {}))
        .await
        .unwrap();
    assert_eq!(unpriced.calls(), 2);
    host.set_max_cost(&id, Some(10.0)).await.unwrap();
    let err = host
        .send_message(&id, "second", Arc::new(|_| {}))
        .await
        .unwrap_err();
    assert!(
        err.contains("budget_stopped") && err.contains("cost is unknown"),
        "{err}"
    );
    assert_eq!(unpriced.calls(), 2);
    host.set_max_cost(&id, None).await.unwrap();
    host.send_message(&id, "third", Arc::new(|_| {}))
        .await
        .unwrap();
    assert_eq!(unpriced.calls(), 3);
}
