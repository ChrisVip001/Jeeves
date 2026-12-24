use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::Duration;

struct FakeModel {
    address: SocketAddr,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
    calls: Arc<std::sync::atomic::AtomicUsize>,
    saw_image: Arc<AtomicBool>,
}

impl FakeModel {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = stop.clone();
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let calls_thread = calls.clone();
        let saw_image = Arc::new(AtomicBool::new(false));
        let saw_image_thread = saw_image.clone();
        let handle = thread::spawn(move || {
            while !stop_thread.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        calls_thread.fetch_add(1, Ordering::Relaxed);
                        let _ = handle_http(&mut stream, &saw_image_thread);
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
            saw_image,
        }
    }

    fn base(&self) -> String {
        format!("http://{}", self.address)
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::Relaxed)
    }

    fn saw_image(&self) -> bool {
        self.saw_image.load(Ordering::Relaxed)
    }
}

impl Drop for FakeModel {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn read_http_request(stream: &mut TcpStream) -> Option<(String, String, Value)> {
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let mut raw = Vec::new();
    let mut buffer = [0u8; 4096];
    let header_end = loop {
        let read = stream.read(&mut buffer).ok()?;
        if read == 0 {
            return None;
        }
        raw.extend_from_slice(&buffer[..read]);
        if let Some(at) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
            break at;
        }
    };
    let head = String::from_utf8_lossy(&raw[..header_end]).into_owned();
    let mut lines = head.lines();
    let request_line = lines.next()?.to_owned();
    let length = lines
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    let body_start = header_end + 4;
    while raw.len() < body_start + length {
        let read = stream.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        raw.extend_from_slice(&buffer[..read]);
    }
    let body = serde_json::from_slice(&raw[body_start..raw.len().min(body_start + length)])
        .unwrap_or(Value::Null);
    Some((head, request_line, body))
}

fn sse(chunks: &[Value]) -> String {
    let mut out = String::new();
    for chunk in chunks {
        out.push_str(&format!("data: {chunk}\n\n"));
    }
    out
}

fn handle_http(stream: &mut TcpStream, saw_image: &AtomicBool) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let Some((_head, request_line, body)) = read_http_request(stream) else {
        return Ok(());
    };
    let path = request_line.split_whitespace().nth(1).unwrap_or("");
    if path.ends_with("/messages") {
        let chunks = vec![
            json!({"type":"message_start","message":{"usage":{"input_tokens":4,"output_tokens":1}}}),
            json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Claude reply"}}),
            json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":2}}),
            json!({"type":"message_stop"}),
        ];
        let body = sse(&chunks);
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.flush();
        return Ok(());
    }
    if path.ends_with("/chat/completions") {
        let chunks = vec![
            json!({"choices":[{"delta":{"role":"assistant","content":"Chat reply"},"finish_reason":null}]}),
            json!({"choices":[{"delta":{},"finish_reason":"stop"}]}),
            json!({"choices":[],"usage":{"prompt_tokens":3,"completion_tokens":2}}),
        ];
        let body = format!("{}data: [DONE]\n\n", sse(&chunks));
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.flush();
        return Ok(());
    }
    let input = body["input"].as_array().cloned().unwrap_or_default();
    for item in &input {
        if item["content"].as_array().is_some_and(|parts| {
            parts
                .iter()
                .any(|part| part["type"].as_str() == Some("input_image"))
        }) {
            saw_image.store(true, Ordering::Relaxed);
        }
    }
    let has_tool_result = input
        .iter()
        .any(|item| item["type"].as_str() == Some("function_call_output"));
    let mut text = String::new();
    for item in input.iter().rev() {
        if item["role"].as_str() == Some("user")
            && let Some(content) = item["content"].as_str()
        {
            text = content.to_owned();
            break;
        }
    }
    let summary_request = body.get("tools").is_none()
        && input.iter().any(|item| {
            item["content"].as_str().is_some_and(|text| {
                text.contains("Summarize the earlier part of this conversation")
            })
        });
    let summary = "Goal: preserve the test session\nConstraints & Preferences: none\nProgress: compacted\nKey Decisions: keep context\nNext Steps: continue\nCritical Context: test facts";
    let chunks = if summary_request {
        vec![
            json!({"type":"response.output_text.delta","delta":summary}),
            json!({"type":"response.completed","response":{
                "status":"completed",
                "output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":summary}]}],
                "usage":{"input_tokens":6,"output_tokens":20}
            }}),
        ]
    } else if text.contains("inspect turn state") && !has_tool_result {
        let arguments = json!({
            "command": r#"printf '%s\n' "$JEEVES_TURN_STATUS"; "$JEEVES_EXECUTABLE" read-public http://127.0.0.1/"#
        });
        vec![json!({"type":"response.completed","response":{
            "status":"completed",
            "output":[{"type":"function_call","call_id":"state","name":"bash","arguments":arguments.to_string()}],
            "usage":{"input_tokens":12,"input_tokens_details":{"cached_tokens":4},"output_tokens":3}
        }})]
    } else if text.contains("run tool") && !has_tool_result {
        vec![
            json!({"type":"response.output_text.delta","delta":"Running bash. "}),
            json!({"type":"response.completed","response":{
                "status":"completed",
                "output":[
                    {"type":"message","role":"assistant","content":[{"type":"output_text","text":"Running bash. "}]},
                    {"type":"function_call","call_id":"call_1","name":"bash","arguments":"{\"command\":\"echo tool-ok > made.txt\"}"}
                ],
                "usage":{"input_tokens":12,"output_tokens":3}
            }}),
        ]
    } else if text.contains("append tool") && !has_tool_result {
        vec![
            json!({"type":"response.output_text.delta","delta":"Appending. "}),
            json!({"type":"response.completed","response":{
                "status":"completed",
                "output":[
                    {"type":"message","role":"assistant","content":[{"type":"output_text","text":"Appending. "}]},
                    {"type":"function_call","call_id":"call_2","name":"bash","arguments":"{\"command\":\"printf 'agent\\\\n' >> merged.txt\"}"}
                ],
                "usage":{"input_tokens":10,"output_tokens":3}
            }}),
        ]
    } else if text.contains("Say hi") {
        vec![
            json!({"type":"response.output_text.delta","delta":"Hello "}),
            json!({"type":"response.output_text.delta","delta":"world"}),
            json!({"type":"response.completed","response":{
                "status":"completed",
                "output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Hello world"}]}],
                "usage":{"input_tokens":10,"output_tokens":5}
            }}),
        ]
    } else {
        vec![
            json!({"type":"response.output_text.delta","delta":"Done tool."}),
            json!({"type":"response.completed","response":{
                "status":"completed",
                "output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Done tool."}]}],
                "usage":{"input_tokens":20,"output_tokens":4}
            }}),
        ]
    };
    let body = sse(&chunks);
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
    Ok(())
}

#[test]
fn native_bash_reads_turn_status_and_public_read_outcome() {
    let model = FakeModel::start();
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let project = temp.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let (code, _, stderr) = run(
        &home,
        &["login", "openai"],
        Some("fake-test-key\n"),
        Some(&project),
    );
    assert_eq!(code, 0, "{stderr}");
    let (code, stdout, stderr) = run(
        &home,
        &[
            "--api-base",
            &model.base(),
            "-p",
            "inspect turn state",
            "--json",
        ],
        None,
        Some(&project),
    );
    assert_eq!(code, 0, "{stderr}");
    let events: Vec<Value> = stdout
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let result = events
        .iter()
        .find(|event| event["type"] == "tool_end")
        .unwrap();
    let mut output = result["output"].as_str().unwrap().lines();
    let status: Value = serde_json::from_str(output.next().unwrap()).unwrap();
    let read: Value = serde_json::from_str(output.next().unwrap()).unwrap();
    assert_eq!(status["model_requests"], 1);
    assert_eq!(status["last_request_input_tokens"], 12);
    assert_eq!(status["uncached_input_tokens"], 8);
    assert_eq!(read["outcome"], "refused");
    assert!(read["http_status"].is_null());
    assert_eq!(events.last().unwrap()["status"], "completed");
    assert_eq!(model.calls(), 2);
}

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_jeeves")
}

fn run(
    home: &Path,
    args: &[&str],
    stdin: Option<&str>,
    cwd: Option<&Path>,
) -> (i32, String, String) {
    let mut command = Command::new(bin());
    command
        .args(args)
        .env("JEEVES_HOME", home)
        .env("JEEVES_MCP_DAEMON_IDLE_SECS", "2")
        .env_remove("OPENAI_API_KEY")
        .env_remove("DEEPSEEK_API_KEY")
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let mut child = command.spawn().unwrap();
    if let Some(input) = stdin {
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
    }
    let output = child.wait_with_output().unwrap();
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn retired_personal_command_is_rejected_before_opening_an_account() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let old = dir.path().join("account.json");
    std::fs::write(&old, "{}").unwrap();
    let (exit, stdout, stderr) = run(
        &home,
        &["personal", "query", old.to_str().unwrap()],
        None,
        None,
    );
    assert_ne!(exit, 0);
    assert!(stdout.is_empty());
    assert!(stderr.contains("Use jeeves follow"));
    assert!(!home.exists());
    assert_eq!(std::fs::read_to_string(&old).unwrap(), "{}");
}

static WEB_TOKEN: std::sync::OnceLock<String> = std::sync::OnceLock::new();

fn http_with_token(
    port: u16,
    method: &str,
    path: &str,
    body: Option<&str>,
    token: Option<&str>,
) -> (u16, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let body = body.unwrap_or("");
    let auth = token
        .map(|token| format!("Authorization: Bearer {token}\r\n"))
        .unwrap_or_default();
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{auth}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    let status = response
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    let body = response
        .split_once("\r\n\r\n")
        .map_or(String::new(), |(_, body)| body.to_owned());
    (status, body)
}

fn http(port: u16, method: &str, path: &str, body: Option<&str>) -> (u16, String) {
    let token = WEB_TOKEN.get().map(String::as_str);
    http_with_token(port, method, path, body, token)
}

fn http_stream_prefix(
    port: u16,
    path: &str,
    extra_headers: &str,
    until: &str,
    timeout_ms: u64,
) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_millis(timeout_ms)))
        .unwrap();
    let token = WEB_TOKEN.get().map(String::as_str).unwrap_or("");
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\n{extra_headers}Connection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).unwrap();
    let mut out = String::new();
    let mut buffer = [0u8; 4096];
    loop {
        match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => {
                out.push_str(&String::from_utf8_lossy(&buffer[..count]));
                if out.contains(until) {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    out
}

fn web_turn(port: u16, id: &str, body: Value) -> Vec<Value> {
    let session = format!("/api/sessions/{id}");
    let (status, history) = http(port, "GET", &session, None);
    assert_eq!(status, 200, "{history}");
    let cursor = serde_json::from_str::<Value>(&history).unwrap()["event_after"]
        .as_u64()
        .expect("live session must return a replay cursor");
    let (status, reply) = http(
        port,
        "POST",
        &format!("{session}/message"),
        Some(&body.to_string()),
    );
    assert_eq!(status, 200, "{reply}");
    assert_eq!(
        serde_json::from_str::<Value>(&reply).unwrap()["result"],
        "started"
    );
    let stream = http_stream_prefix(
        port,
        &format!("{session}/events"),
        &format!("Last-Event-ID: {cursor}\r\n"),
        "\"type\":\"idle\"",
        10000,
    );
    assert!(stream.contains("\"type\":\"idle\""), "{stream}");
    let events: Vec<Value> = stream
        .lines()
        .filter_map(|line| serde_json::from_str(line.strip_prefix("data: ")?).ok())
        .collect();
    assert!(
        events
            .iter()
            .any(|event| event["type"] == "turn_end" && event["status"] == "replied"),
        "{stream}"
    );
    events
}

fn web_reply_text(events: &[Value]) -> String {
    events
        .iter()
        .filter(|event| event["type"] == "text")
        .filter_map(|event| event["delta"].as_str())
        .collect()
}

#[test]
fn general_headless_tools_sessions_and_web() {
    let model = FakeModel::start();
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let project = temp.path().join("project");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&project).unwrap();

    let (rc, stdout, stderr) = run(
        &home,
        &["login", "openai"],
        Some("sk-secret-general\n"),
        Some(&project),
    );
    assert_eq!(rc, 0, "{stderr}");
    assert!(stdout.contains("Saved OPENAI_API_KEY"));
    assert!(!stdout.contains("sk-secret-general"));
    let auth_path = home.join("general").join("auth.json");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&auth_path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    // Persist a test connection for the web subcommand (which uses saved config).
    std::fs::write(
        home.join("general").join("config.json"),
        json!({
            "provider": "openai-responses",
            "model": "gpt-test",
            "api_base": model.base(),
            "api_key_env": "OPENAI_API_KEY",
            "reasoning": "medium"
        })
        .to_string(),
    )
    .unwrap();

    let base = [
        "--provider",
        "openai-responses",
        "--model",
        "gpt-test",
        "--api-base",
        &model.base(),
    ];
    let mut args = base.to_vec();
    args.extend(["--cwd", project.to_str().unwrap(), "-p", "Say hi"]);
    let (rc, stdout, stderr) = run(&home, &args, None, Some(&project));
    assert_eq!(rc, 0, "{stderr}");
    assert_eq!(stdout, "Hello world\n");
    assert_eq!(model.calls(), 1);

    let mut args = base.to_vec();
    args.extend(["--cwd", project.to_str().unwrap(), "-p", "run tool"]);
    let (rc, stdout, stderr) = run(&home, &args, None, Some(&project));
    assert_eq!(rc, 0, "{stderr}");
    assert!(
        stdout.contains("Running bash.") && stdout.contains("Done tool."),
        "{stdout}"
    );
    assert_eq!(
        std::fs::read_to_string(project.join("made.txt")).unwrap(),
        "tool-ok\n"
    );
    assert!(
        stderr.contains("echo tool-ok") && stderr.contains("exit 0"),
        "{stderr}"
    );

    let (rc, sessions, stderr) = run(&home, &["sessions"], None, Some(&project));
    assert_eq!(rc, 0, "{stderr}");
    assert!(
        sessions.contains("run tool") && sessions.contains("Say hi"),
        "{sessions}"
    );

    // -c continues the latest session with a user follow-up in kernel state.
    let mut args = vec!["-c"];
    args.extend(base);
    args.extend(["--cwd", project.to_str().unwrap(), "-p", "Say hi", "--json"]);
    let (rc, stdout, stderr) = run(&home, &args, None, Some(&project));
    assert_eq!(rc, 0, "{stderr}");
    let lines: Vec<Value> = stdout
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    assert!(
        lines.iter().any(|line| line["type"] == "text_delta"),
        "{stdout}"
    );
    let result = lines.last().unwrap();
    assert_eq!(result["type"], "result");
    assert_eq!(result["status"], "completed");
    assert_eq!(result["answer"], "Hello world");
    let (rc, sessions, _) = run(&home, &["sessions"], None, Some(&project));
    assert_eq!(rc, 0);
    assert_eq!(sessions.lines().count(), 2, "{sessions}");
    let session_id = result["sessionId"].as_str().unwrap().to_owned();

    let (rc, exported, stderr) = run(
        &home,
        &["sessions", "export", &session_id],
        None,
        Some(&project),
    );
    assert_eq!(rc, 0, "{stderr}");
    assert!(
        exported.contains("## General") && exported.contains("Hello world"),
        "{exported}"
    );

    let (rc, status, _) = run(&home, &["status"], None, Some(&project));
    assert_eq!(rc, 0);
    assert!(
        status.contains("key OPENAI_API_KEY: saved in auth.json"),
        "{status}"
    );

    // Keep the limits endpoint away from any installed user account.
    let bin_dir = temp.path().join("bin");
    std::fs::create_dir(&bin_dir).unwrap();
    std::os::unix::fs::symlink("/usr/bin/false", bin_dir.join("codex")).unwrap();
    let path = std::env::join_paths(std::iter::once(bin_dir).chain(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    )))
    .unwrap();
    let mut web = Command::new(bin())
        .env("PATH", path)
        .args(["web", "--port", "0", "--no-open", "--json"])
        .env("JEEVES_HOME", &home)
        .env_remove("OPENAI_API_KEY")
        .env_remove("DEEPSEEK_API_KEY")
        .current_dir(&project)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    use std::io::BufRead;
    let mut reader = std::io::BufReader::new(web.stdout.take().unwrap());
    reader.read_line(&mut line).unwrap();
    let info: Value = serde_json::from_str(&line).unwrap();
    let signed_url = info["url"].as_str().unwrap();
    let (base_url, token) = signed_url
        .split_once("?token=")
        .expect("the web address must carry a sign-in token");
    let port: u16 = base_url
        .rsplit(':')
        .next()
        .unwrap()
        .trim_end_matches('/')
        .parse()
        .unwrap();
    WEB_TOKEN.set(token.to_owned()).unwrap();
    let (status, index) = http(port, "GET", "/", None);
    assert_eq!(status, 200);
    assert!(
        index.contains("Jeeves") && index.contains("app.js") && index.contains("workbench.js"),
        "{index}"
    );
    // API requests without the token are refused.
    let (status, _) = http_with_token(port, "GET", "/api/config", None, None);
    assert_eq!(status, 403);
    let (status, config) = http(port, "GET", "/api/config", None);
    assert_eq!(status, 200);
    let config: Value = serde_json::from_str(&config).unwrap();
    assert_eq!(config["model"], "gpt-test");
    assert_eq!(config["key_ready"], true);
    // `web --background` reuses the running server recorded in the state file.
    let background = Command::new(bin())
        .args(["web", "--background"])
        .env("JEEVES_HOME", &home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert!(
        background.status.success(),
        "{}",
        String::from_utf8_lossy(&background.stderr)
    );
    let first = String::from_utf8_lossy(&background.stdout);
    let reused: Value = serde_json::from_str(first.lines().next().unwrap_or("{}")).unwrap();
    assert_eq!(reused["reused"], true, "{reused}");
    assert_eq!(reused["url"], signed_url, "{reused}");
    let (status, created) = http(
        port,
        "POST",
        "/api/sessions",
        Some(&json!({"cwd": project}).to_string()),
    );
    assert_eq!(status, 201);
    let created: Value = serde_json::from_str(&created).unwrap();
    let web_session = created["meta"]["id"].as_str().unwrap().to_owned();
    let web_task =
        json!({"action":"create","id":"release","title":"Prepare release","session":web_session});
    let (status, task_body) = http(port, "POST", "/api/tasks", Some(&web_task.to_string()));
    assert_eq!(status, 200, "{task_body}");
    let task: Value = serde_json::from_str(&task_body).unwrap();
    assert_eq!(task["sessions"][0]["id"], web_session);
    let (rc, grant, error) = run(
        &home,
        &["task", "issue-device", "release", "phone"],
        None,
        Some(&project),
    );
    assert_eq!(rc, 0, "{error}");
    let grant: Value = serde_json::from_str(&grant).unwrap();
    let device = grant["token"].as_str().unwrap();
    let (_, local_task, _) = run(&home, &["task", "release"], None, Some(&project));
    assert_eq!(serde_json::from_str::<Value>(&local_task).unwrap(), task);
    let (status, mobile) = http_with_token(port, "GET", "/api/tasks/release", None, Some(device));
    assert_eq!(status, 200, "{mobile}");
    assert_eq!(
        serde_json::from_str::<Value>(&mobile).unwrap(),
        json!({"id":"release","title":"Prepare release","revision":1,"follow_ups":[]})
    );
    for (method, path) in [
        ("GET", "/api/tasks"),
        ("GET", "/api/tasks/another"),
        ("GET", "/api/sessions"),
        ("GET", "/api/follow-ups"),
        ("GET", "/api/ticket"),
        ("POST", "/api/tasks"),
        ("POST", "/api/follow-ups"),
    ] {
        assert_eq!(
            http_with_token(port, method, path, None, Some(device)).0,
            403,
            "{method} {path}"
        );
    }
    let (rc, _, error) = run(
        &home,
        &["task", "revoke-device", "phone"],
        None,
        Some(&project),
    );
    assert_eq!(rc, 0, "{error}");
    assert_eq!(
        http_with_token(port, "GET", "/api/tasks/release", None, Some(device)).0,
        403
    );
    let stream = web_turn(port, &web_session, json!({"text": "Say hi"}));
    assert_eq!(web_reply_text(&stream), "Hello world");
    let tiny_png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    let image_stream = web_turn(
        port,
        &web_session,
        json!({"text": "Describe this image", "images": [tiny_png]}),
    );
    assert_eq!(web_reply_text(&image_stream), "Hello world");
    assert!(
        image_stream
            .iter()
            .any(|event| event["type"] == "user" && event["images"] == 1)
    );
    assert!(
        model.saw_image(),
        "model request did not contain input_image"
    );
    let (status, loaded) = http(port, "GET", &format!("/api/sessions/{web_session}"), None);
    assert_eq!(status, 200);
    assert!(loaded.contains("Hello world"), "{loaded}");
    let (status, files) = http(
        port,
        "GET",
        &format!("/api/sessions/{web_session}/files"),
        None,
    );
    assert_eq!(status, 200);
    assert!(files.contains("made.txt"), "{files}");
    let (status, file) = http(
        port,
        "GET",
        &format!("/api/sessions/{web_session}/file?path=made.txt"),
        None,
    );
    assert_eq!(status, 200);
    assert!(file.contains("tool-ok"), "{file}");
    let (status, traversal) = http(
        port,
        "GET",
        &format!("/api/sessions/{web_session}/file?path=../secret"),
        None,
    );
    assert_eq!(status, 400);
    assert!(traversal.contains("error"), "{traversal}");
    let (status, diff) = http(
        port,
        "GET",
        &format!("/api/sessions/{web_session}/diff"),
        None,
    );
    assert_eq!(status, 200);
    assert!(diff.contains("diff"), "{diff}");
    let (status, terminal) = http(
        port,
        "POST",
        &format!("/api/sessions/{web_session}/terminal"),
        Some(&json!({"command": "echo web-term > web-term.txt"}).to_string()),
    );
    assert_eq!(status, 200);
    assert!(terminal.contains("web-term"), "{terminal}");
    assert_eq!(
        std::fs::read_to_string(project.join("web-term.txt")).unwrap(),
        "web-term\n"
    );
    let (status, models) = http(port, "GET", "/api/models", None);
    assert_eq!(status, 200);
    assert!(models.contains("gpt-test"), "{models}");
    let (status, skills) = http(
        port,
        "GET",
        &format!("/api/sessions/{web_session}/skills"),
        None,
    );
    assert_eq!(status, 200);
    assert!(skills.contains("items"), "{skills}");
    let (status, mcp) = http(port, "GET", "/api/mcp", None);
    assert_eq!(status, 200);
    assert!(mcp.contains("servers"), "{mcp}");
    let (status, started) = http(
        port,
        "POST",
        &format!("/api/sessions/{web_session}/terminal/start"),
        Some("{}"),
    );
    assert_eq!(status, 200);
    let term_id = serde_json::from_str::<Value>(&started).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, _) = http(
        port,
        "POST",
        &format!("/api/sessions/{web_session}/terminal/input"),
        Some(&json!({"id": term_id, "data": "echo persistent-ok\n"}).to_string()),
    );
    assert_eq!(status, 200);
    let mut seen = String::new();
    let mut after = 0u64;
    for _ in 0..40 {
        let (status, output) = http(
            port,
            "GET",
            &format!("/api/sessions/{web_session}/terminal/output?id={term_id}&after={after}"),
            None,
        );
        assert_eq!(status, 200);
        let data: Value = serde_json::from_str(&output).unwrap();
        if let Some(text) = data["output"].as_str() {
            seen.push_str(text);
        }
        after = data["next"].as_u64().unwrap_or(after);
        if seen.contains("persistent-ok") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(80));
    }
    assert!(
        seen.contains("persistent-ok"),
        "persistent terminal output: {seen:?}"
    );
    let (status, _) = http(
        port,
        "POST",
        &format!("/api/sessions/{web_session}/terminal/close"),
        Some(&json!({"id": term_id}).to_string()),
    );
    assert_eq!(status, 200);
    let (status, forked) = http(
        port,
        "POST",
        &format!("/api/sessions/{web_session}/fork"),
        Some("{}"),
    );
    assert_eq!(status, 200);
    let forked_id = serde_json::from_str::<Value>(&forked).unwrap()["meta"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, _) = http(port, "DELETE", &format!("/api/sessions/{forked_id}"), None);
    assert_eq!(status, 200);
    let (status, renamed) = http(
        port,
        "PATCH",
        &format!("/api/sessions/{web_session}"),
        Some(&json!({"title": "Renamed via web"}).to_string()),
    );
    assert_eq!(status, 200);
    assert!(renamed.contains("Renamed via web"), "{renamed}");
    let (status, config) = http(
        port,
        "POST",
        "/api/config",
        Some(&json!({"reasoning": "high"}).to_string()),
    );
    assert_eq!(status, 200);
    assert!(config.contains("high"), "{config}");
    let (status, login) = http(
        port,
        "POST",
        "/api/login",
        Some(&json!({"key": "sk-web-saved", "api_key_env": "WEB_TEST_KEY"}).to_string()),
    );
    assert_eq!(status, 200);
    assert!(login.contains("WEB_TEST_KEY"), "{login}");
    let auth: Value = serde_json::from_str(
        &std::fs::read_to_string(home.join("general").join("auth.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(auth["api_keys"]["WEB_TEST_KEY"], "sk-web-saved");

    // Parity endpoints: settings, overview, search, projects, context, changes,
    // previews, export, flags, suggestions, branch and rewind.
    let (status, settings) = http(port, "GET", "/api/settings", None);
    assert_eq!(status, 200);
    assert!(
        settings.contains("web_theme") && settings.contains("next_question"),
        "{settings}"
    );
    let (status, updated) = http(
        port,
        "POST",
        "/api/settings",
        Some(&json!({"key": "web_theme", "value": "light"}).to_string()),
    );
    assert_eq!(status, 200);
    assert!(updated.contains("light"), "{updated}");
    let (status, bad_setting) = http(
        port,
        "POST",
        "/api/settings",
        Some(&json!({"key": "web_theme", "value": "neon"}).to_string()),
    );
    assert_eq!(status, 400, "{bad_setting}");
    let (status, overview) = http(
        port,
        "GET",
        &format!("/api/state?cwd={}", project.to_str().unwrap()),
        None,
    );
    assert_eq!(status, 200);
    assert!(
        overview.contains("projects") && overview.contains("no_project"),
        "{overview}"
    );
    assert!(
        overview.contains("made.txt")
            || overview.contains("web_session")
            || overview.contains("\"sessions\""),
        "{overview}"
    );
    let (status, search) = http(port, "GET", "/api/search?q=Say%20hi", None);
    assert_eq!(status, 200);
    assert!(
        search.contains("hits") && search.contains("projects"),
        "{search}"
    );
    let granted = temp.path().join("granted");
    std::fs::create_dir(&granted).unwrap();
    let (status, response) = http(
        port,
        "POST",
        "/api/projects",
        Some(&json!({"path": granted, "action":"trust"}).to_string()),
    );
    assert_eq!(status, 200, "{response}");
    let canonical_grant = granted.canonicalize().unwrap();
    let original = temp.path().join("previous");
    std::fs::rename(&granted, original).unwrap();
    std::os::unix::fs::symlink(&project, &granted).unwrap();
    let (status, pinned) = http(
        port,
        "POST",
        "/api/projects",
        Some(&json!({"path": project, "action": "pin"}).to_string()),
    );
    assert_eq!(status, 200);
    assert!(pinned.contains("pinned"), "{pinned}");
    let grants = &serde_json::from_str::<Value>(&pinned).unwrap()["prefs"]["trusted"];
    let recorded = &grants[canonical_grant.to_str().unwrap()];
    assert!(recorded["files"].is_object(), "{recorded}");
    assert!(
        grants[project.canonicalize().unwrap().to_str().unwrap()].is_null(),
        "renaming a folder or symlinking another path never transfers trust"
    );
    let (status, flag) = http(
        port,
        "POST",
        &format!("/api/sessions/{web_session}/flag"),
        Some(&json!({"name": "pinned", "on": true}).to_string()),
    );
    assert_eq!(status, 200);
    assert!(
        flag.contains("\"pinned\": true") || flag.contains("\"pinned\":true"),
        "{flag}"
    );
    let (status, flagged) = http(port, "GET", &format!("/api/sessions/{web_session}"), None);
    assert_eq!(status, 200);
    assert!(
        flagged.contains("asset_ticket") && flagged.contains("extras"),
        "{flagged}"
    );
    let (status, ctx) = http(
        port,
        "GET",
        &format!("/api/sessions/{web_session}/context"),
        None,
    );
    assert_eq!(status, 200);
    let ctx: Value = serde_json::from_str(&ctx).unwrap();
    assert_eq!(ctx["model"], "gpt-test");
    assert!(ctx["limit"].as_u64().unwrap_or(0) > 0, "{ctx}");
    assert!(ctx["model_calls"].as_u64().unwrap_or(0) >= 2, "{ctx}");
    let (status, changes) = http(
        port,
        "GET",
        &format!("/api/sessions/{web_session}/changes"),
        None,
    );
    assert_eq!(status, 200);
    let changes: Value = serde_json::from_str(&changes).unwrap();
    assert!(
        changes["files"].is_array() && changes["patch"].is_string(),
        "{changes}"
    );
    let (status, info) = http(
        port,
        "GET",
        &format!("/api/sessions/{web_session}/file-info?path=made.txt"),
        None,
    );
    assert_eq!(status, 200);
    let info: Value = serde_json::from_str(&info).unwrap();
    assert_eq!(info["kind"], "text");
    assert_eq!(info["editable"], true);
    let (status, preview) = http(
        port,
        "GET",
        &format!("/api/sessions/{web_session}/file-preview?path=made.txt"),
        None,
    );
    assert_eq!(status, 200);
    assert!(preview.contains("tool-ok"), "{preview}");
    let (status, download) = http(
        port,
        "GET",
        &format!("/api/sessions/{web_session}/download?path=made.txt"),
        None,
    );
    assert_eq!(status, 200);
    assert!(download.contains("tool-ok"), "{download}");
    let (status, md) = http(
        port,
        "GET",
        &format!("/api/sessions/{web_session}/export?format=md"),
        None,
    );
    assert_eq!(status, 200);
    assert!(
        md.contains("## General") && md.contains("Hello world"),
        "{md}"
    );
    let (status, page) = http(
        port,
        "GET",
        &format!("/api/sessions/{web_session}/export?format=html"),
        None,
    );
    assert_eq!(status, 200);
    assert!(
        page.contains("<!doctype html>") && page.contains("Hello world"),
        "{page}"
    );
    let (status, preview) = http(
        port,
        "GET",
        &format!("/api/sessions/{web_session}/rewind-preview?n=0"),
        None,
    );
    assert_eq!(status, 200);
    assert!(
        preview.contains("\"n\": 0") || preview.contains("\"n\":0"),
        "{preview}"
    );
    let (status, suggestion) = http(
        port,
        "POST",
        &format!("/api/sessions/{web_session}/suggestion"),
        Some(&json!({"cancel": true}).to_string()),
    );
    assert_eq!(status, 200);
    assert!(suggestion.contains("suggestions"), "{suggestion}");
    let (status, branch) = http(
        port,
        "POST",
        &format!("/api/sessions/{web_session}/branch"),
        Some(&json!({"n": 0}).to_string()),
    );
    assert_eq!(status, 200);
    let branch: Value = serde_json::from_str(&branch).unwrap();
    let branch_id = branch["meta"]["id"].as_str().unwrap().to_owned();
    assert_ne!(branch_id, web_session);
    assert!(
        branch["meta"]["title"]
            .as_str()
            .unwrap()
            .contains("(branch)")
    );
    let (status, _) = http(port, "DELETE", &format!("/api/sessions/{branch_id}"), None);
    assert_eq!(status, 200);
    // Delete now moves to trash; restore brings the session back.
    let (status, _) = http(port, "DELETE", &format!("/api/sessions/{branch_id}"), None);
    assert_eq!(status, 404);
    let (status, state) = http(
        port,
        "POST",
        "/api/workbench/restore",
        Some(&json!({"id": branch_id}).to_string()),
    );
    assert_eq!(status, 200, "{state}");
    assert!(state.contains("(branch)"), "{state}");
    let (status, _) = http(port, "DELETE", &format!("/api/sessions/{branch_id}"), None);
    assert_eq!(status, 200);
    let (status, purged) = http(
        port,
        "POST",
        "/api/workbench/purge",
        Some(&json!({"trash": true}).to_string()),
    );
    assert_eq!(status, 200, "{purged}");

    // Rewind a dedicated session completely (conversation and files).
    let (status, created) = http(
        port,
        "POST",
        "/api/sessions",
        Some(&json!({"cwd": project}).to_string()),
    );
    assert_eq!(status, 201);
    let rewind_id = serde_json::from_str::<Value>(&created).unwrap()["meta"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let stream = web_turn(port, &rewind_id, json!({"text": "Say hi"}));
    assert_eq!(web_reply_text(&stream), "Hello world");
    let (status, rewound) = http(
        port,
        "POST",
        &format!("/api/sessions/{rewind_id}/rewind"),
        Some(&json!({"n": 0, "what": "both"}).to_string()),
    );
    assert_eq!(status, 200, "{rewound}");
    let rewound: Value = serde_json::from_str(&rewound).unwrap();
    assert_eq!(rewound["text"], "Say hi");
    assert!(
        rewound["state"]["transcript"]
            .as_array()
            .unwrap()
            .is_empty(),
        "{rewound}"
    );
    let (status, _) = http(port, "DELETE", &format!("/api/sessions/{rewind_id}"), None);
    assert_eq!(status, 200);
    let (status, _) = http(
        port,
        "POST",
        "/api/workbench/purge",
        Some(&json!({"trash": true}).to_string()),
    );
    assert_eq!(status, 200);

    // ---- Second parity batch -------------------------------------------------
    // SSE event stream, Last-Event-ID replay, context editing/compaction, cost,
    // snapshot overwrite protection and workbench management.
    let (status, created) = http(
        port,
        "POST",
        "/api/sessions",
        Some(&json!({"cwd": project}).to_string()),
    );
    assert_eq!(status, 201);
    let ctx_id = serde_json::from_str::<Value>(&created).unwrap()["meta"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    web_turn(port, &ctx_id, json!({"text": "Say hi"}));
    let events_path = format!("/api/sessions/{ctx_id}/events");
    let hello = http_stream_prefix(port, &events_path, "", "\"type\":\"hello\"", 4000);
    assert!(
        hello.contains("text/event-stream") && hello.contains("\"type\":\"hello\""),
        "{hello}"
    );
    let replay = http_stream_prefix(
        port,
        &events_path,
        "Last-Event-ID: 0\r\n",
        "\"type\":\"text\"",
        4000,
    );
    assert!(
        replay.contains("id: ") && replay.contains("\"type\":\"text\""),
        "{replay}"
    );
    // A follow-up turn adds a user exchange to the kernel history for editing.
    web_turn(port, &ctx_id, json!({"text": "Say hi"}));
    let (status, ctx_json) = http(
        port,
        "GET",
        &format!("/api/sessions/{ctx_id}/context"),
        None,
    );
    assert_eq!(status, 200);
    let ctx_val: Value = serde_json::from_str(&ctx_json).unwrap();
    let user_index = ctx_val["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["kind"] == "user" && item["history_index"].is_u64())
        .and_then(|item| item["history_index"].as_u64())
        .expect("a user context item");
    let (status, dropped) = http(
        port,
        "POST",
        &format!("/api/sessions/{ctx_id}/context"),
        Some(&json!({"action": "drop", "indices": [user_index]}).to_string()),
    );
    assert_eq!(status, 200, "{dropped}");
    let (status, compacted) = http(
        port,
        "POST",
        &format!("/api/sessions/{ctx_id}/context"),
        Some(&json!({"action": "compact"}).to_string()),
    );
    assert_eq!(status, 200, "{compacted}");
    let compacted: Value = serde_json::from_str(&compacted).unwrap();
    assert!(
        !compacted["summary"].as_str().unwrap_or("").is_empty(),
        "{compacted}"
    );
    let after_compact = web_turn(port, &ctx_id, json!({"text": "Say hi"}));
    assert_eq!(web_reply_text(&after_compact), "Hello world");
    let (status, unqueued) = http(
        port,
        "POST",
        &format!("/api/sessions/{ctx_id}/unqueue"),
        Some(&json!({"text": "nothing"}).to_string()),
    );
    assert_eq!(status, 200);
    assert!(unqueued.contains("\"removed\":false"), "{unqueued}");
    // Edit assistant text and raw state; edit tool call arguments and results.
    let (status, ctx_json) = http(
        port,
        "GET",
        &format!("/api/sessions/{ctx_id}/context"),
        None,
    );
    assert_eq!(status, 200);
    let ctx_val: Value = serde_json::from_str(&ctx_json).unwrap();
    let assistant_index = ctx_val["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["kind"] == "assistant" && item["history_index"].is_u64())
        .and_then(|item| item["history_index"].as_u64())
        .expect("an assistant context item");
    let (status, edited_assistant) = http(
        port,
        "POST",
        &format!("/api/sessions/{ctx_id}/context"),
        Some(
            &json!({
                "action": "edit",
                "kind": "assistant",
                "index": assistant_index,
                "text": "Edited helper answer"
            })
            .to_string(),
        ),
    );
    assert_eq!(status, 200, "{edited_assistant}");
    assert!(
        edited_assistant.contains("Edited helper answer"),
        "{edited_assistant}"
    );
    let (status, raw_json) = http(
        port,
        "GET",
        &format!("/api/sessions/{ctx_id}/context?raw=1"),
        None,
    );
    assert_eq!(status, 200);
    let raw_val: Value = serde_json::from_str(&raw_json).unwrap();
    assert!(raw_val["raw_state"].is_object(), "{raw_json}");
    let (status, replaced) = http(
        port,
        "POST",
        &format!("/api/sessions/{ctx_id}/context"),
        Some(
            &json!({
                "action": "replace_state",
                "state": raw_val["raw_state"],
                "prompt": "Restored context prompt"
            })
            .to_string(),
        ),
    );
    assert_eq!(status, 200, "{replaced}");
    let (status, bad_state) = http(
        port,
        "POST",
        &format!("/api/sessions/{ctx_id}/context"),
        Some(&json!({"action": "replace_state", "state": {"bad": 1}}).to_string()),
    );
    assert_eq!(status, 400, "{bad_state}");
    let (status, created) = http(
        port,
        "POST",
        "/api/sessions",
        Some(&json!({"cwd": project}).to_string()),
    );
    assert_eq!(status, 201);
    let tool_id = serde_json::from_str::<Value>(&created).unwrap()["meta"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    web_turn(port, &tool_id, json!({"text": "run tool"}));
    let (status, tool_ctx) = http(
        port,
        "GET",
        &format!("/api/sessions/{tool_id}/context"),
        None,
    );
    assert_eq!(status, 200);
    let tool_val: Value = serde_json::from_str(&tool_ctx).unwrap();
    let call_item = tool_val["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["kind"] == "call")
        .cloned()
        .expect("a tool call context item");
    let (status, edited_call) = http(
        port,
        "POST",
        &format!("/api/sessions/{tool_id}/context"),
        Some(
            &json!({
                "action": "edit",
                "kind": "call",
                "index": call_item["history_index"],
                "call_index": call_item["call_index"],
                "text": "echo edited-tool > edited.txt"
            })
            .to_string(),
        ),
    );
    assert_eq!(status, 200, "{edited_call}");
    assert!(edited_call.contains("edited-tool"), "{edited_call}");
    let result_item = tool_val["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["kind"] == "result")
        .cloned()
        .expect("a tool result context item");
    let (status, edited_result) = http(
        port,
        "POST",
        &format!("/api/sessions/{tool_id}/context"),
        Some(
            &json!({
                "action": "edit",
                "kind": "result",
                "index": result_item["history_index"],
                "obs_index": result_item["obs_index"],
                "text": "edited-output"
            })
            .to_string(),
        ),
    );
    assert_eq!(status, 200, "{edited_result}");
    assert!(edited_result.contains("edited-output"), "{edited_result}");
    let (status, _) = http(port, "DELETE", &format!("/api/sessions/{tool_id}"), None);
    assert_eq!(status, 200);
    // Real cost accounting for a priced model.
    let (status, _) = http(
        port,
        "POST",
        &format!("/api/sessions/{ctx_id}/config"),
        Some(&json!({"key": "model", "value": "gpt-6.2-sol"}).to_string()),
    );
    assert_eq!(status, 200);
    web_turn(port, &ctx_id, json!({"text": "Say hi"}));
    let (status, info_json) = http(port, "GET", &format!("/api/sessions/{ctx_id}"), None);
    assert_eq!(status, 200);
    let info: Value = serde_json::from_str(&info_json).unwrap();
    assert_eq!(info["meta"]["cost_known"], true, "{info}");
    assert!(
        info["meta"]["cost_usd"].as_f64().unwrap_or(0.0) > 0.0,
        "{info}"
    );
    // Workbench state merge, metadata, global skills, scripts, advanced, connections.
    let (status, state_patch) = http(
        port,
        "POST",
        "/api/workbench/state",
        Some(&json!({"changes": {"jeeves.test": "a"}, "client": "c1", "seq": 1}).to_string()),
    );
    assert_eq!(status, 200);
    assert!(state_patch.contains("jeeves.test"), "{state_patch}");
    let _ = http(
        port,
        "POST",
        "/api/workbench/state",
        Some(&json!({"changes": {"jeeves.test": "stale"}, "client": "c1", "seq": 1}).to_string()),
    );
    let (status, state_get) = http(port, "GET", "/api/workbench/state", None);
    assert_eq!(status, 200);
    assert!(
        state_get.contains("\"jeeves.test\": \"a\"") || state_get.contains("\"jeeves.test\":\"a\""),
        "{state_get}"
    );
    let (status, metadata) = http(
        port,
        "GET",
        "/api/workbench/model-metadata?model=gpt-6.2-sol",
        None,
    );
    assert_eq!(status, 200);
    assert!(
        metadata.contains("\"known\": true") || metadata.contains("\"known\":true"),
        "{metadata}"
    );
    let (status, added_skill) = http(
        port,
        "POST",
        "/api/workbench/skill",
        Some(
            &json!({"name": "web-test-skill", "text": "# Skill\nDo things.", "replace": true})
                .to_string(),
        ),
    );
    assert_eq!(status, 200, "{added_skill}");
    let (status, skills) = http(port, "GET", "/api/workbench/skills", None);
    assert_eq!(status, 200);
    assert!(skills.contains("web-test-skill"), "{skills}");
    let (status, removed_skill) = http(
        port,
        "POST",
        "/api/workbench/skill",
        Some(&json!({"name": "web-test-skill", "remove": true, "confirm": true}).to_string()),
    );
    assert_eq!(status, 200, "{removed_skill}");
    let (status, scripts) = http(
        port,
        "POST",
        "/api/workbench/scripts",
        Some(
            &json!({"session": ctx_id, "items": [{"name": "build", "command": "echo build"}]})
                .to_string(),
        ),
    );
    assert_eq!(status, 200, "{scripts}");
    assert!(scripts.contains("echo build"), "{scripts}");
    let (status, advanced) = http(
        port,
        "POST",
        "/api/workbench/advanced",
        Some(&json!({"values": {"reasoning_effort": "high"}}).to_string()),
    );
    assert_eq!(status, 200, "{advanced}");
    assert!(advanced.contains("high"), "{advanced}");
    let (status, retired_compaction) = http(
        port,
        "POST",
        "/api/workbench/advanced",
        Some(&json!({"values": {"compaction": {"enabled": true}}}).to_string()),
    );
    assert_eq!(status, 400, "{retired_compaction}");
    assert!(retired_compaction.contains("Unknown advanced setting"));
    for key in [
        "bash_timeout_s",
        "retry_budget_s",
        "shell_environment_policy",
        "request_max_retries",
        "stream_max_retries",
        "unbounded_connection_retries",
        "stream_idle_timeout_ms",
    ] {
        let (status, response) = http(
            port,
            "POST",
            "/api/workbench/advanced",
            Some(&json!({"values": {(key): null}}).to_string()),
        );
        assert_eq!(status, 400, "{response}");
        assert!(response.contains(key), "{response}");
    }
    let (status, bad_advanced) = http(
        port,
        "POST",
        "/api/workbench/advanced",
        Some(&json!({"values": {"bogus": 1}}).to_string()),
    );
    assert_eq!(status, 400, "{bad_advanced}");
    // Multi-account ChatGPT pool: switch and remove a pooled account.
    let auth_path = home.join("general").join("auth.json");
    let mut auth_value: Value = serde_json::from_str(
        &std::fs::read_to_string(&auth_path).unwrap_or_else(|_| "{}".to_owned()),
    )
    .unwrap_or_else(|_| json!({}));
    if !auth_value["accounts"].is_object() {
        auth_value["accounts"] = json!({});
    }
    if !auth_value["account_pool"].is_object() {
        auth_value["account_pool"] = json!({});
    }
    auth_value["accounts"]["chatgpt"] = json!({
        "email": "one@example.invalid",
        "access_token": "token-one",
        "refresh_token": "refresh-one",
        "expires_at": 9_999_999_999u64,
        "client_id": "test",
        "resource": "https://api.openai.com/v1",
    });
    auth_value["account_pool"]["chatgpt"] = json!([{
        "id": "two@example.invalid",
        "email": "two@example.invalid",
        "access_token": "token-two",
        "refresh_token": "refresh-two",
        "expires_at": 9_999_999_999u64,
        "client_id": "test",
        "resource": "https://api.openai.com/v1",
    }]);
    std::fs::write(&auth_path, serde_json::to_vec_pretty(&auth_value).unwrap()).unwrap();
    let (status, accounts) = http(port, "GET", "/api/workbench/accounts", None);
    assert_eq!(status, 200, "{accounts}");
    assert!(
        accounts.contains("one@example.invalid") && accounts.contains("two@example.invalid"),
        "{accounts}"
    );
    let (status, switched) = http(
        port,
        "POST",
        "/api/workbench/account",
        Some(
            &json!({"service": "chatgpt", "action": "switch", "id": "two@example.invalid"})
                .to_string(),
        ),
    );
    assert_eq!(status, 200, "{switched}");
    let switched_value: Value = serde_json::from_str(&switched).unwrap();
    assert_eq!(
        switched_value["items"][0]["active"]["email"], "two@example.invalid",
        "{switched}"
    );
    let (status, switched_back) = http(
        port,
        "POST",
        "/api/workbench/account",
        Some(
            &json!({"service": "chatgpt", "action": "switch", "id": "one@example.invalid"})
                .to_string(),
        ),
    );
    assert_eq!(status, 200, "{switched_back}");
    let (status, removed_account) = http(
        port,
        "POST",
        "/api/workbench/account",
        Some(
            &json!({"service": "chatgpt", "action": "remove", "id": "two@example.invalid"})
                .to_string(),
        ),
    );
    assert_eq!(status, 200, "{removed_account}");
    assert!(
        !removed_account.contains("two@example.invalid"),
        "{removed_account}"
    );
    let (status, restored_config) = http(
        port,
        "POST",
        "/api/workbench/advanced",
        Some(
            &json!({"values": {
                "provider": "openai-responses",
                "model": "gpt-test",
                "api_base": model.base(),
                "api_key_env": "OPENAI_API_KEY",
                "auth": "",
                "reasoning_effort": "medium"
            }})
            .to_string(),
        ),
    );
    assert_eq!(status, 200, "{restored_config}");
    // Restore the original auth file so later turns keep the saved API key.
    if let Ok(auth_text) = std::fs::read_to_string(home.join("general").join("auth.json"))
        && let Ok(mut restored) = serde_json::from_str::<Value>(&auth_text)
        && let Some(accounts) = restored["accounts"].as_object_mut()
    {
        accounts.remove("chatgpt");
    }
    if let Ok(text) = std::fs::read_to_string(&auth_path)
        && let Ok(mut restored) = serde_json::from_str::<Value>(&text)
        && let Some(accounts) = restored["accounts"].as_object_mut()
    {
        accounts.remove("chatgpt");
        let _ = std::fs::write(&auth_path, serde_json::to_vec_pretty(&restored).unwrap());
    }
    let (status, connections) = http(port, "GET", "/api/workbench/connections", None);
    assert_eq!(status, 200);
    assert!(connections.contains("\"active\""), "{connections}");
    let (status, saved_conn) = http(
        port,
        "POST",
        "/api/workbench/connection",
        Some(
            &json!({
                "action": "save",
                "id": "test-conn",
                "name": "Test connection",
                "config": {
                    "provider": "openai-responses",
                    "model": "gpt-test",
                    "api_base": model.base(),
                    "api_key_env": "OPENAI_API_KEY",
                    "reasoning": "medium",
                    "auth": "",
                    "theme": "dark"
                }
            })
            .to_string(),
        ),
    );
    assert_eq!(status, 200, "{saved_conn}");
    let (status, _) = http(
        port,
        "POST",
        "/api/workbench/connection",
        Some(&json!({"action": "activate", "id": "test-conn"}).to_string()),
    );
    assert_eq!(status, 200);
    let (status, restored_conn) = http(
        port,
        "POST",
        "/api/workbench/connection",
        Some(&json!({"action": "activate", "id": "current"}).to_string()),
    );
    assert_eq!(status, 200, "{restored_conn}");
    let (status, _) = http(
        port,
        "POST",
        "/api/workbench/connection",
        Some(&json!({"action": "remove", "id": "test-conn"}).to_string()),
    );
    assert_eq!(status, 200);
    std::fs::write(project.join("sample.csv"), "name,value\nAlpha,1\nBeta,2\n").unwrap();
    let (status, csv) = http(
        port,
        "GET",
        &format!("/api/sessions/{ctx_id}/csv?path=sample.csv"),
        None,
    );
    assert_eq!(status, 200);
    assert!(
        csv.contains("Alpha") && csv.contains("\"cut\":false"),
        "{csv}"
    );
    let _ = std::fs::remove_file(project.join("sample.csv"));
    // Model icons, isolated HTML preview and Office document previews.
    let (status, icon) = http(port, "GET", "/api/model-icons/openai.svg", None);
    assert_eq!(status, 200);
    assert!(
        icon.contains("<svg") && icon.to_lowercase().contains("openai"),
        "{icon}"
    );
    let (status, icons) = http(
        port,
        "POST",
        "/api/model-icons",
        Some(&json!({"models": ["claude-sonnet-4-6", "mystery-model"]}).to_string()),
    );
    assert_eq!(status, 200);
    assert!(
        icons.contains("\"claude-sonnet-4-6\":\"claude-color\"")
            || icons.contains("\"claude-sonnet-4-6\": \"claude-color\""),
        "{icons}"
    );
    std::fs::write(
        project.join("preview.html"),
        "<html><body><h1>Isolated Preview</h1></body></html>",
    )
    .unwrap();
    let (status, preview_info) = http(
        port,
        "GET",
        &format!("/api/sessions/{ctx_id}/file-preview?path=preview.html"),
        None,
    );
    assert_eq!(status, 200);
    let preview_info: Value = serde_json::from_str(&preview_info).unwrap();
    let preview_url = preview_info["preview_url"]
        .as_str()
        .expect("html preview_url");
    let without_scheme = preview_url.trim_start_matches("http://");
    let (host_port, path_part) = without_scheme.split_once('/').unwrap();
    let preview_port: u16 = host_port.rsplit(':').next().unwrap().parse().unwrap();
    let mut preview_stream = TcpStream::connect(("127.0.0.1", preview_port)).unwrap();
    let request = format!(
        "GET /{path_part} HTTP/1.1\r\nHost: 127.0.0.1:{preview_port}\r\nConnection: close\r\n\r\n"
    );
    preview_stream.write_all(request.as_bytes()).unwrap();
    let mut preview_response = String::new();
    preview_stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    preview_stream
        .read_to_string(&mut preview_response)
        .unwrap();
    assert!(
        preview_response.contains("200 OK")
            && preview_response.contains("Isolated Preview")
            && preview_response.contains("Content-Security-Policy: sandbox"),
        "{preview_response}"
    );
    let zip_ok = std::process::Command::new("zip")
        .arg("-v")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false);
    if zip_ok {
        let office = temp.path().join("office-src");
        std::fs::create_dir_all(office.join("word")).unwrap();
        std::fs::write(
            office.join("word/document.xml"),
            "<w:document><w:body><w:p><w:r><w:t>Hello Office</w:t></w:r></w:p><w:p><w:r><w:t>Second paragraph</w:t></w:r></w:p></w:body></w:document>",
        )
        .unwrap();
        let status = std::process::Command::new("zip")
            .args(["-qr", project.join("sample.docx").to_str().unwrap(), "."])
            .current_dir(&office)
            .status()
            .unwrap();
        assert!(status.success());
        std::fs::create_dir_all(office.join("xl/worksheets")).unwrap();
        std::fs::write(
            office.join("xl/sharedStrings.xml"),
            "<sst><si><t>Name</t></si><si><t>Alpha</t></si></sst>",
        )
        .unwrap();
        std::fs::write(
            office.join("xl/worksheets/sheet1.xml"),
            "<worksheet><sheetData><row><c t=\"s\"><v>0</v></c></row><row><c t=\"s\"><v>1</v></c><c><v>42</v></c></row></sheetData></worksheet>",
        )
        .unwrap();
        let status = std::process::Command::new("zip")
            .args(["-qr", project.join("sample.xlsx").to_str().unwrap(), "."])
            .current_dir(&office)
            .status()
            .unwrap();
        assert!(status.success());
        let (status, docx) = http(
            port,
            "GET",
            &format!("/api/sessions/{ctx_id}/file-preview?path=sample.docx"),
            None,
        );
        assert_eq!(status, 200);
        assert!(
            docx.contains("Hello Office") && docx.contains("Second paragraph"),
            "{docx}"
        );
        let (status, xlsx) = http(
            port,
            "GET",
            &format!("/api/sessions/{ctx_id}/file-preview?path=sample.xlsx"),
            None,
        );
        assert_eq!(status, 200);
        assert!(xlsx.contains("\"Alpha\"") && xlsx.contains("42"), "{xlsx}");
        let _ = std::fs::remove_file(project.join("sample.docx"));
        let _ = std::fs::remove_file(project.join("sample.xlsx"));
    }
    let _ = std::fs::remove_file(project.join("preview.html"));
    // Workbench terminal wrapper.
    let (status, started_term) = http(
        port,
        "POST",
        "/api/workbench/terminal",
        Some(&json!({"session": ctx_id, "action": "start", "name": "demo"}).to_string()),
    );
    assert_eq!(status, 200, "{started_term}");
    let term_id = serde_json::from_str::<Value>(&started_term).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, resized) = http(
        port,
        "POST",
        "/api/workbench/terminal",
        Some(
            &json!({"session": ctx_id, "action": "resize", "id": term_id, "rows": 24, "cols": 100})
                .to_string(),
        ),
    );
    assert_eq!(status, 200, "{resized}");
    assert!(resized.contains("\"rows\":24"), "{resized}");
    let (status, _) = http(
        port,
        "POST",
        "/api/workbench/terminal",
        Some(
            &json!({"session": ctx_id, "action": "input", "id": term_id, "text": "echo wb-term-ok\nstty size\n"})
                .to_string(),
        ),
    );
    assert_eq!(status, 200);
    let mut seen = String::new();
    for _ in 0..60 {
        let (status, listing) = http(
            port,
            "GET",
            &format!("/api/workbench/terminals?session={ctx_id}"),
            None,
        );
        assert_eq!(status, 200);
        if listing.contains("wb-term-ok") && listing.replace("\\r", "").contains("24 100") {
            seen = listing;
            break;
        }
        seen = listing;
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(
        seen.contains("wb-term-ok") && seen.replace("\\r", "").contains("24 100"),
        "workbench terminal output: {seen}"
    );
    let (status, _) = http(
        port,
        "POST",
        "/api/workbench/terminal",
        Some(&json!({"session": ctx_id, "action": "close", "id": term_id}).to_string()),
    );
    assert_eq!(status, 200);
    let (status, restarted) = http(
        port,
        "POST",
        &format!("/api/sessions/{ctx_id}/terminal/start"),
        Some("{}"),
    );
    assert_eq!(status, 200, "{restarted}");
    let restarted_id = serde_json::from_str::<Value>(&restarted).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut restored = String::new();
    for _ in 0..30 {
        let (status, listing) = http(
            port,
            "GET",
            &format!("/api/sessions/{ctx_id}/terminal/output?id={restarted_id}&after=0"),
            None,
        );
        assert_eq!(status, 200);
        if listing.contains("wb-term-ok") {
            restored = listing;
            break;
        }
        restored = listing;
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(
        restored.contains("wb-term-ok"),
        "terminal scrollback was not restored: {restored}"
    );
    let (status, history) = http(
        port,
        "GET",
        &format!("/api/sessions/{ctx_id}/terminal/history"),
        None,
    );
    assert_eq!(status, 200);
    assert!(history.contains("wb-term-ok"), "{history}");
    let (status, _) = http(
        port,
        "POST",
        &format!("/api/sessions/{ctx_id}/terminal/close"),
        Some(&json!({"id": restarted_id}).to_string()),
    );
    assert_eq!(status, 200);
    // Private workspaces: create, list, promote (copy/move) and clean up.
    let (status, ws_created) = http(
        port,
        "POST",
        "/api/sessions",
        Some(&json!({"workspace": true}).to_string()),
    );
    assert_eq!(status, 201, "{ws_created}");
    let ws_view: Value = serde_json::from_str(&ws_created).unwrap();
    let ws_id = ws_view["meta"]["id"].as_str().unwrap().to_owned();
    let ws_cwd = ws_view["meta"]["cwd"].as_str().unwrap().to_owned();
    assert!(
        ws_cwd.contains("/workspaces/") && std::path::Path::new(&ws_cwd).is_dir(),
        "{ws_cwd}"
    );
    std::fs::write(
        std::path::Path::new(&ws_cwd).join("private.txt"),
        "private\n",
    )
    .unwrap();
    let (status, ws_list) = http(port, "GET", "/api/workbench/workspaces", None);
    assert_eq!(status, 200);
    assert!(
        ws_list.contains(&ws_id) && ws_list.contains("private.txt")
            || ws_list.contains("\"files\": 1")
            || ws_list.contains("\"files\":1"),
        "{ws_list}"
    );
    let (status, _) = http(
        port,
        "POST",
        "/api/workbench/cleanup",
        Some(&json!({"id": ws_id, "confirm": "wrong"}).to_string()),
    );
    assert_eq!(status, 400);
    let (status, cleanup_busy) = http(
        port,
        "POST",
        "/api/workbench/cleanup",
        Some(&json!({"id": ws_id, "confirm": ws_id}).to_string()),
    );
    assert_eq!(status, 409, "{cleanup_busy}");
    let promoted_copy = temp.path().join("promoted-copy");
    let (status, copied) = http(
        port,
        "POST",
        "/api/workbench/promote",
        Some(
            &json!({"session": ws_id, "destination": promoted_copy.to_string_lossy()}).to_string(),
        ),
    );
    assert_eq!(status, 200, "{copied}");
    assert!(
        copied.contains("\"original_kept\":true") || copied.contains("\"original_kept\": true"),
        "{copied}"
    );
    assert_eq!(
        std::fs::read_to_string(promoted_copy.join("private.txt")).unwrap(),
        "private\n"
    );
    let (status, ws2_created) = http(
        port,
        "POST",
        "/api/sessions",
        Some(&json!({"workspace": true, "title": "Move me"}).to_string()),
    );
    assert_eq!(status, 201);
    let ws2_view: Value = serde_json::from_str(&ws2_created).unwrap();
    let ws2_id = ws2_view["meta"]["id"].as_str().unwrap().to_owned();
    std::fs::write(
        std::path::Path::new(ws2_view["meta"]["cwd"].as_str().unwrap()).join("move.txt"),
        "move\n",
    )
    .unwrap();
    let moved_dest = temp.path().join("promoted-move");
    let (status, unconfirmed) = http(
        port,
        "POST",
        "/api/workbench/promote",
        Some(
            &json!({"session": ws2_id, "destination": moved_dest.to_string_lossy(), "move": true})
                .to_string(),
        ),
    );
    assert_eq!(status, 400, "{unconfirmed}");
    let (status, moved) = http(
        port,
        "POST",
        "/api/workbench/promote",
        Some(
            &json!({"session": ws2_id, "destination": moved_dest.to_string_lossy(), "move": true, "confirm": true})
                .to_string(),
        ),
    );
    assert_eq!(status, 200, "{moved}");
    assert!(
        moved.contains("\"original_kept\":false") || moved.contains("\"original_kept\": false"),
        "{moved}"
    );
    assert_eq!(
        std::fs::read_to_string(moved_dest.join("move.txt")).unwrap(),
        "move\n"
    );
    let (status, moved_session) = http(port, "GET", &format!("/api/sessions/{ws2_id}"), None);
    assert_eq!(status, 200);
    let moved_session: Value = serde_json::from_str(&moved_session).unwrap();
    assert_eq!(
        std::fs::canonicalize(moved_session["meta"]["cwd"].as_str().unwrap())
            .unwrap()
            .to_string_lossy(),
        std::fs::canonicalize(&moved_dest)
            .unwrap()
            .to_string_lossy()
    );
    let (status, cleaned) = http(
        port,
        "POST",
        "/api/workbench/cleanup",
        Some(&json!({"id": ws2_id, "confirm": ws2_id}).to_string()),
    );
    assert_eq!(status, 200, "{cleaned}");
    let (status, _) = http(port, "DELETE", &format!("/api/sessions/{ws_id}"), None);
    assert_eq!(status, 200);
    let (status, cleanup_trash_owner) = http(
        port,
        "POST",
        "/api/workbench/cleanup",
        Some(&json!({"id": ws_id, "confirm": ws_id}).to_string()),
    );
    assert_eq!(status, 409, "{cleanup_trash_owner}");
    let (status, _) = http(
        port,
        "POST",
        "/api/workbench/purge",
        Some(&json!({"trash": true}).to_string()),
    );
    assert_eq!(status, 200);
    let (status, cleanup_ws) = http(
        port,
        "POST",
        "/api/workbench/cleanup",
        Some(&json!({"id": ws_id, "confirm": ws_id}).to_string()),
    );
    assert_eq!(status, 200, "{cleanup_ws}");
    assert!(!std::path::Path::new(&ws_cwd).exists());
    let (status, _) = http(port, "DELETE", &format!("/api/sessions/{ws2_id}"), None);
    assert_eq!(status, 200);
    let (status, _) = http(
        port,
        "POST",
        "/api/workbench/purge",
        Some(&json!({"trash": true}).to_string()),
    );
    assert_eq!(status, 200);
    // Limits endpoints (shape + validation; the helper may be absent or signed out).
    let (status, limits) = http(port, "GET", "/api/workbench/limits", None);
    assert_eq!(status, 200, "{limits}");
    assert!(
        limits.contains("chatgpt") && limits.contains("\"items\""),
        "{limits}"
    );
    let (status, bad_install) = http(
        port,
        "POST",
        "/api/workbench/limits-install",
        Some(&json!({"service": "chatgpt", "confirm": false}).to_string()),
    );
    assert_eq!(status, 400, "{bad_install}");

    // Gateway advanced configuration routes a new session and validates URLs.
    let (status, saved_gateway) = http(
        port,
        "POST",
        "/api/workbench/advanced",
        Some(
            &json!({"values": {"gateway": {
                "api_base": model.base(),
                "api_key_env": "OPENAI_API_KEY",
                "accounts": {"claude-": "work"}
            }}})
            .to_string(),
        ),
    );
    assert_eq!(status, 200, "{saved_gateway}");
    assert!(saved_gateway.contains("gateway"), "{saved_gateway}");
    let (status, bad_gateway) = http(
        port,
        "POST",
        "/api/workbench/advanced",
        Some(&json!({"values": {"gateway": {"api_base": "ftp://bad"}}}).to_string()),
    );
    assert_eq!(status, 400, "{bad_gateway}");
    let (status, gateway_session) = http(
        port,
        "POST",
        "/api/sessions",
        Some(&json!({"cwd": project}).to_string()),
    );
    assert_eq!(status, 201);
    let gateway_session = serde_json::from_str::<Value>(&gateway_session).unwrap()["meta"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let gateway_reply = web_turn(port, &gateway_session, json!({"text": "Say hi"}));
    assert_eq!(web_reply_text(&gateway_reply), "Hello world");
    let (status, _) = http(
        port,
        "DELETE",
        &format!("/api/sessions/{gateway_session}"),
        None,
    );
    assert_eq!(status, 200);
    let (status, _) = http(
        port,
        "POST",
        "/api/workbench/advanced",
        Some(&json!({"values": {"gateway": null}}).to_string()),
    );
    assert_eq!(status, 200);

    // Snapshot overwrite protection and force rewind + put-back.
    let protect = temp.path().join("protect");
    std::fs::create_dir_all(&protect).unwrap();
    let (status, created) = http(
        port,
        "POST",
        "/api/sessions",
        Some(&json!({"cwd": protect}).to_string()),
    );
    assert_eq!(status, 201);
    let protect_id = serde_json::from_str::<Value>(&created).unwrap()["meta"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    web_turn(port, &protect_id, json!({"text": "run tool"}));
    assert_eq!(
        std::fs::read_to_string(protect.join("made.txt")).unwrap(),
        "tool-ok\n"
    );
    std::fs::write(protect.join("made.txt"), "user-edit\n").unwrap();
    let (status, conflict) = http(
        port,
        "POST",
        &format!("/api/sessions/{protect_id}/rewind"),
        Some(&json!({"n": 0, "what": "code"}).to_string()),
    );
    assert_eq!(status, 400, "{conflict}");
    assert!(conflict.contains("Nothing was restored"), "{conflict}");
    assert_eq!(
        std::fs::read_to_string(protect.join("made.txt")).unwrap(),
        "user-edit\n"
    );
    let (status, forced) = http(
        port,
        "POST",
        &format!("/api/sessions/{protect_id}/rewind"),
        Some(&json!({"n": 0, "what": "code", "force": true}).to_string()),
    );
    assert_eq!(status, 200, "{forced}");
    assert!(forced.contains("overwritten"), "{forced}");
    assert!(!protect.join("made.txt").exists());
    let (status, put_back) = http(
        port,
        "POST",
        &format!("/api/sessions/{protect_id}/put-back"),
        Some("{}"),
    );
    assert_eq!(status, 200, "{put_back}");
    assert_eq!(
        std::fs::read_to_string(protect.join("made.txt")).unwrap(),
        "user-edit\n"
    );
    let (status, _) = http(port, "DELETE", &format!("/api/sessions/{protect_id}"), None);
    assert_eq!(status, 200);
    // Non-conflicting edits in the same file merge with a line-level 3-way merge.
    let merged_dir = temp.path().join("merged");
    std::fs::create_dir_all(&merged_dir).unwrap();
    std::fs::write(merged_dir.join("merged.txt"), "line1\nline2\nline3\n").unwrap();
    let (status, created) = http(
        port,
        "POST",
        "/api/sessions",
        Some(&json!({"cwd": merged_dir}).to_string()),
    );
    assert_eq!(status, 201);
    let merged_id = serde_json::from_str::<Value>(&created).unwrap()["meta"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    web_turn(port, &merged_id, json!({"text": "append tool"}));
    assert!(
        std::fs::read_to_string(merged_dir.join("merged.txt"))
            .unwrap()
            .ends_with("agent\n")
    );
    std::fs::write(
        merged_dir.join("merged.txt"),
        "user-line1\nline2\nline3\nagent\n",
    )
    .unwrap();
    let (status, merged_rewind) = http(
        port,
        "POST",
        &format!("/api/sessions/{merged_id}/rewind"),
        Some(&json!({"n": 0, "what": "code"}).to_string()),
    );
    assert_eq!(status, 200, "{merged_rewind}");
    assert!(
        merged_rewind.contains("\"overwritten\":[]")
            || merged_rewind.contains("\"overwritten\": []"),
        "{merged_rewind}"
    );
    let merged_text = std::fs::read_to_string(merged_dir.join("merged.txt")).unwrap();
    assert!(
        merged_text.contains("user-line1") && !merged_text.contains("agent"),
        "{merged_text}"
    );
    let (status, _) = http(port, "DELETE", &format!("/api/sessions/{merged_id}"), None);
    assert_eq!(status, 200);
    // Linked worktree and merge-back workflow.
    let repo_dir = temp.path().join("git-repo");
    std::fs::create_dir_all(&repo_dir).unwrap();
    std::fs::write(repo_dir.join("base.txt"), "base\n").unwrap();
    for args in [
        vec!["init", "-b", "main"],
        vec!["config", "user.name", "Jeeves Test"],
        vec!["config", "user.email", "test@example.invalid"],
        vec!["add", "base.txt"],
        vec!["commit", "-m", "base"],
    ] {
        let status = Command::new("git")
            .args(&args)
            .current_dir(&repo_dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }
    let (status, created) = http(
        port,
        "POST",
        "/api/sessions",
        Some(&json!({"cwd": repo_dir}).to_string()),
    );
    assert_eq!(status, 201);
    let repo_session = serde_json::from_str::<Value>(&created).unwrap()["meta"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    // Structured Git status, diffs, history and summary.
    std::fs::write(repo_dir.join("change.txt"), "hello\n").unwrap();
    let sid_repo = format!("/api/workbench/git?session={repo_session}");
    let (status, git_state) = http(port, "GET", &sid_repo, None);
    assert_eq!(status, 200, "{git_state}");
    let git_state: Value = serde_json::from_str(&git_state).unwrap();
    assert_eq!(git_state["branch"], "main", "{git_state}");
    let untracked_row = git_state["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["path"] == "change.txt")
        .cloned()
        .expect("untracked file row");
    assert_eq!(untracked_row["index"], "?");
    assert_eq!(untracked_row["worktree"], "?");
    let diff_url =
        format!("/api/workbench/git-diff?session={repo_session}&path=change.txt&untracked=1");
    let (status, untracked_diff) = http(port, "GET", &diff_url, None);
    assert_eq!(status, 200, "{untracked_diff}");
    assert!(untracked_diff.contains("+hello"), "{untracked_diff}");
    let (status, staged_op) = http(
        port,
        "POST",
        "/api/workbench/git",
        Some(
            &json!({"session": repo_session, "action": "stage", "paths": ["change.txt"]})
                .to_string(),
        ),
    );
    assert_eq!(status, 200, "{staged_op}");
    let staged_url =
        format!("/api/workbench/git-diff?session={repo_session}&path=change.txt&staged=1");
    let (status, staged_diff) = http(port, "GET", &staged_url, None);
    assert_eq!(status, 200, "{staged_diff}");
    assert!(staged_diff.contains("+hello"), "{staged_diff}");
    let (status, committed_change) = http(
        port,
        "POST",
        "/api/workbench/git",
        Some(
            &json!({"session": repo_session, "action": "commit", "message": "structured change"})
                .to_string(),
        ),
    );
    assert_eq!(status, 200, "{committed_change}");
    let (status, clean_state) = http(port, "GET", &sid_repo, None);
    assert_eq!(status, 200);
    let clean_state: Value = serde_json::from_str(&clean_state).unwrap();
    assert_eq!(clean_state["files"].as_array().unwrap().len(), 0);
    assert_eq!(clean_state["commits"][0]["subject"], "structured change");
    let head_hash = clean_state["commits"][0]["hash"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, shown) = http(
        port,
        "GET",
        &format!("/api/workbench/git-commit?session={repo_session}&commit={head_hash}"),
        None,
    );
    assert_eq!(status, 200, "{shown}");
    assert!(
        shown.contains("structured change") && shown.contains("hello"),
        "{shown}"
    );
    let (status, summary) = http(
        port,
        "GET",
        &format!("/api/workbench/git-summary?session={repo_session}"),
        None,
    );
    assert_eq!(status, 200, "{summary}");
    let summary: Value = serde_json::from_str(&summary).unwrap();
    assert_eq!(summary["branch"], "main");
    assert_eq!(summary["default"], "main");
    assert_eq!(summary["changes"], 0);
    std::fs::write(
        repo_dir.join(".gitattributes"),
        "tracked.txt filter=custom-filter\n",
    )
    .unwrap();
    std::fs::write(repo_dir.join("tracked.txt"), "one\n").unwrap();
    for args in [
        vec!["config", "filter.custom-filter.clean", "cat"],
        vec!["add", ".gitattributes", "tracked.txt"],
        vec!["commit", "-m", "attributes"],
    ] {
        let status = Command::new("git")
            .args(&args)
            .current_dir(&repo_dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }
    std::fs::write(repo_dir.join("tracked.txt"), "two\n").unwrap();
    let (status, filtered_state) = http(port, "GET", &sid_repo, None);
    assert_eq!(status, 200);
    let filtered_state: Value = serde_json::from_str(&filtered_state).unwrap();
    let filtered_row = filtered_state["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["path"] == "tracked.txt")
        .cloned()
        .expect("filtered tracked file row");
    assert_eq!(filtered_row["unchecked"], true, "{filtered_row}");
    let status = Command::new("git")
        .args(["checkout", "--", "tracked.txt"])
        .current_dir(&repo_dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success());

    let (status, worktree) = http(
        port,
        "POST",
        "/api/workbench/git",
        Some(
            &json!({"session": repo_session, "action": "worktree-add", "branch": "feature-x"})
                .to_string(),
        ),
    );
    assert_eq!(status, 200, "{worktree}");
    let worktree_path = serde_json::from_str::<Value>(&worktree).unwrap()["path"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        std::path::Path::new(&worktree_path).is_dir(),
        "{worktree_path}"
    );
    let (status, created) = http(
        port,
        "POST",
        "/api/sessions",
        Some(&json!({"cwd": worktree_path}).to_string()),
    );
    assert_eq!(status, 201);
    let wt_session = serde_json::from_str::<Value>(&created).unwrap()["meta"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    std::fs::write(
        std::path::Path::new(&worktree_path).join("feature.txt"),
        "feature\n",
    )
    .unwrap();
    let (status, committed) = http(
        port,
        "POST",
        "/api/workbench/git",
        Some(
            &json!({"session": wt_session, "action": "commit", "message": "add feature"})
                .to_string(),
        ),
    );
    assert_eq!(status, 200, "{committed}");
    let (status, merged_back) = http(
        port,
        "POST",
        "/api/workbench/git",
        Some(&json!({"session": wt_session, "action": "merge-back", "confirm": true}).to_string()),
    );
    assert_eq!(status, 200, "{merged_back}");
    assert!(
        merged_back.contains("\"into\":\"main\"") || merged_back.contains("\"into\": \"main\""),
        "{merged_back}"
    );
    assert_eq!(
        std::fs::read_to_string(repo_dir.join("feature.txt")).unwrap(),
        "feature\n"
    );
    // Project scripts belong to the main project and setup scripts run in new worktrees.
    let (status, setup_saved) = http(
        port,
        "POST",
        "/api/workbench/scripts",
        Some(
            &json!({"session": repo_session, "items": [{"name": "prepare", "command": "echo setup-ran > setup.txt", "setup": true}]})
                .to_string(),
        ),
    );
    assert_eq!(status, 200, "{setup_saved}");
    assert!(
        setup_saved.contains("\"setup\":true") || setup_saved.contains("\"setup\": true"),
        "{setup_saved}"
    );
    let stored_config = std::fs::read_to_string(home.join("general").join("config.json")).unwrap();
    assert!(
        stored_config.contains("project_scripts") && stored_config.contains("prepare"),
        "{stored_config}"
    );
    assert!(!home.join("general").join("projects.json").exists());
    // Worktree session creation groups under the main project and protects removal.
    let (status, wt_created) = http(
        port,
        "POST",
        "/api/sessions",
        Some(&json!({"cwd": repo_dir, "worktree": {"branch": "feature-y"}}).to_string()),
    );
    assert_eq!(status, 201, "{wt_created}");
    let wt_created: Value = serde_json::from_str(&wt_created).unwrap();
    let managed_id = wt_created["meta"]["id"].as_str().unwrap().to_owned();
    let managed_cwd = wt_created["meta"]["cwd"].as_str().unwrap().to_owned();
    assert_eq!(wt_created["meta"]["worktree"]["branch"], "feature-y");
    let repo_canonical = repo_dir
        .canonicalize()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert_eq!(
        wt_created["meta"]["worktree"]["project"],
        repo_canonical.as_str()
    );
    assert!(
        managed_cwd.contains("/worktrees/git-repo/"),
        "{managed_cwd}"
    );
    assert_eq!(
        std::fs::read_to_string(std::path::Path::new(&managed_cwd).join("setup.txt")).unwrap(),
        "setup-ran\n"
    );
    let (status, wt_scripts) = http(
        port,
        "GET",
        &format!("/api/workbench/scripts?session={managed_id}"),
        None,
    );
    assert_eq!(status, 200, "{wt_scripts}");
    assert!(wt_scripts.contains("prepare"), "{wt_scripts}");
    let (status, overview) = http(port, "GET", "/api/state", None);
    assert_eq!(status, 200);
    let overview: Value = serde_json::from_str(&overview).unwrap();
    let projects = overview["projects"].as_array().unwrap();
    let repo_project = projects
        .iter()
        .find(|project| project["path"] == repo_canonical.as_str())
        .expect("main project entry");
    assert!(
        repo_project["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|session| session["id"] == managed_id.as_str())
    );
    assert!(
        !projects
            .iter()
            .any(|project| project["path"] == managed_cwd.as_str())
    );
    let _ = std::fs::remove_file(std::path::Path::new(&managed_cwd).join("setup.txt"));
    let (status, protected) = http(
        port,
        "POST",
        "/api/workbench/git",
        Some(
            &json!({"session": repo_session, "action": "worktree-remove", "path": managed_cwd, "confirm": true})
                .to_string(),
        ),
    );
    assert_eq!(status, 400, "{protected}");
    assert!(
        protected.contains("Move active conversations"),
        "{protected}"
    );
    let (status, _) = http(port, "DELETE", &format!("/api/sessions/{managed_id}"), None);
    assert_eq!(status, 200);
    let (status, removed_wt) = http(
        port,
        "POST",
        "/api/workbench/git",
        Some(
            &json!({"session": repo_session, "action": "worktree-remove", "path": managed_cwd, "confirm": true})
                .to_string(),
        ),
    );
    assert_eq!(status, 200, "{removed_wt}");
    assert!(!std::path::Path::new(&managed_cwd).exists());

    // Push target/expect guards and branch validation.
    let bare_remote = temp.path().join("remote.git");
    let status = Command::new("git")
        .args(["init", "--bare", "--quiet", bare_remote.to_str().unwrap()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success());
    let status = Command::new("git")
        .args(["remote", "add", "origin", bare_remote.to_str().unwrap()])
        .current_dir(&repo_dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success());
    let (status, wrong_push) = http(
        port,
        "POST",
        "/api/workbench/git",
        Some(&json!({"session": repo_session, "action": "push", "confirm": true, "expect": "wrong/main"}).to_string()),
    );
    assert_eq!(status, 400, "{wrong_push}");
    assert!(wrong_push.contains("push target changed"), "{wrong_push}");
    let (status, pushed) = http(
        port,
        "POST",
        "/api/workbench/git",
        Some(&json!({"session": repo_session, "action": "push", "confirm": true, "expect": "origin/main"}).to_string()),
    );
    assert_eq!(status, 200, "{pushed}");
    let (status, planned) = http(port, "GET", &sid_repo, None);
    assert_eq!(status, 200);
    let planned: Value = serde_json::from_str(&planned).unwrap();
    assert_eq!(planned["push_to"], "origin/main", "{planned}");
    let (status, bad_branch) = http(
        port,
        "POST",
        "/api/workbench/git",
        Some(
            &json!({"session": repo_session, "action": "branch", "name": "bad..branch"})
                .to_string(),
        ),
    );
    assert_eq!(status, 400, "{bad_branch}");
    // Web `!` shell commands, endpoint keys, service health and config repair.
    let (status, shell_result) = http(
        port,
        "POST",
        &format!("/api/sessions/{ctx_id}/shell"),
        Some(
            &json!({"command": "echo shell-ok && echo shared > shell-shared.txt", "share": true})
                .to_string(),
        ),
    );
    assert_eq!(status, 200, "{shell_result}");
    assert!(
        shell_result.contains("shell-ok") && shell_result.contains("\"shared\":true"),
        "{shell_result}"
    );
    assert_eq!(
        std::fs::read_to_string(project.join("shell-shared.txt")).unwrap(),
        "shared\n"
    );
    let (status, shell_view) = http(port, "GET", &format!("/api/sessions/{ctx_id}"), None);
    assert_eq!(status, 200);
    let shell_view: Value = serde_json::from_str(&shell_view).unwrap();
    let shell_entry = shell_view["transcript"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|entry| entry["kind"] == "shell")
        .cloned()
        .expect("persisted shell transcript entry");
    assert_eq!(shell_entry["shared"], true);
    assert!(
        shell_entry["output"]
            .as_str()
            .unwrap_or("")
            .contains("shell-ok")
    );
    // Directory-by-directory file browsing with containment.
    std::fs::create_dir_all(project.join("sub")).unwrap();
    std::fs::write(project.join("sub/nested.txt"), "nested\n").unwrap();
    let (status, top_files) = http(
        port,
        "GET",
        &format!("/api/workbench/files?session={ctx_id}&path=."),
        None,
    );
    assert_eq!(status, 200, "{top_files}");
    let top_files: Value = serde_json::from_str(&top_files).unwrap();
    let sub_row = top_files["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "sub")
        .cloned()
        .expect("sub folder");
    assert_eq!(sub_row["directory"], true);
    assert!(sub_row["path"].as_str().unwrap_or("").ends_with("/sub"));
    let (status, sub_files) = http(
        port,
        "GET",
        &format!("/api/workbench/files?session={ctx_id}&path=sub"),
        None,
    );
    assert_eq!(status, 200, "{sub_files}");
    assert!(
        sub_files.contains("nested.txt") && sub_files.contains("\"relative\":\"sub\"")
            || sub_files.contains("\"relative\": \"sub\""),
        "{sub_files}"
    );
    let (status, escaped) = http(
        port,
        "GET",
        &format!("/api/workbench/files?session={ctx_id}&path=.."),
        None,
    );
    assert_eq!(status, 400, "{escaped}");
    let (status, endpoint_saved) = http(
        port,
        "POST",
        "/api/workbench/endpoint-key",
        Some(&json!({"name": "CUSTOM_TEST_API_KEY", "key": "endpoint-secret"}).to_string()),
    );
    assert_eq!(status, 200, "{endpoint_saved}");
    let auth_path = home.join("general").join("auth.json");
    assert!(
        std::fs::read_to_string(&auth_path)
            .unwrap()
            .contains("CUSTOM_TEST_API_KEY")
    );
    let (status, endpoint_cleared) = http(
        port,
        "POST",
        "/api/workbench/endpoint-key",
        Some(&json!({"name": "CUSTOM_TEST_API_KEY", "key": null}).to_string()),
    );
    assert_eq!(status, 200, "{endpoint_cleared}");
    assert!(
        !std::fs::read_to_string(&auth_path)
            .unwrap()
            .contains("CUSTOM_TEST_API_KEY")
    );
    let (status, bad_key) = http(
        port,
        "POST",
        "/api/workbench/endpoint-key",
        Some(&json!({"name": "lowercase", "key": "x"}).to_string()),
    );
    assert_eq!(status, 400, "{bad_key}");
    let (status, health) = http(port, "GET", "/api/workbench/health", None);
    assert_eq!(status, 200, "{health}");
    let health: Value = serde_json::from_str(&health).unwrap();
    assert_eq!(health["config_ok"], true, "{health}");
    assert_eq!(health["git"], true, "{health}");
    assert!(health["started"].as_u64().unwrap_or(0) > 0);
    assert!(health["disk_free"].as_u64().unwrap_or(0) > 0);
    assert!(health.get("ui_bytes").is_some() && health.get("terminals").is_some());
    let config_path = home.join("general").join("config.json");
    let original_config = std::fs::read_to_string(&config_path).unwrap_or_else(|_| "{}".to_owned());
    std::fs::write(&config_path, "{broken json").unwrap();
    let (status, broken_health) = http(port, "GET", "/api/workbench/health", None);
    assert_eq!(status, 200);
    let broken_health: Value = serde_json::from_str(&broken_health).unwrap();
    assert_eq!(broken_health["config_ok"], false, "{broken_health}");
    assert!(broken_health["config_error"].as_str().is_some());
    let (status, repaired) = http(
        port,
        "POST",
        "/api/workbench/repair-config",
        Some(&json!({"confirm": true}).to_string()),
    );
    assert_eq!(status, 200, "{repaired}");
    let repaired: Value = serde_json::from_str(&repaired).unwrap();
    let backup = repaired["backup"].as_str().unwrap();
    assert_eq!(std::fs::read(backup).unwrap(), b"{broken json");
    std::fs::write(&config_path, original_config).unwrap();
    let (status, _) = http(
        port,
        "POST",
        "/api/workbench/advanced",
        Some(
            &json!({"values": {
                "provider": "openai-responses",
                "model": "gpt-test",
                "api_base": model.base(),
                "api_key_env": "OPENAI_API_KEY",
                "auth": "",
                "reasoning_effort": "medium"
            }})
            .to_string(),
        ),
    );
    assert_eq!(status, 200);

    let (status, _) = http(
        port,
        "DELETE",
        &format!("/api/sessions/{repo_session}"),
        None,
    );
    assert_eq!(status, 200);
    let (status, _) = http(port, "DELETE", &format!("/api/sessions/{wt_session}"), None);
    assert_eq!(status, 200);
    let (status, _) = http(port, "DELETE", &format!("/api/sessions/{ctx_id}"), None);
    assert_eq!(status, 200);
    let (status, _) = http(
        port,
        "POST",
        "/api/workbench/purge",
        Some(&json!({"trash": true}).to_string()),
    );
    assert_eq!(status, 200);

    let (status, _) = http(
        port,
        "DELETE",
        &format!("/api/sessions/{web_session}"),
        None,
    );
    assert_eq!(status, 200);
    let (status, stopped) = http(port, "POST", "/api/shutdown", Some("{}"));
    assert_eq!(status, 200, "{stopped}");
    assert_eq!(serde_json::from_str::<Value>(&stopped).unwrap()["ok"], true);
    assert!(web.wait().unwrap().success());
    assert!(!home.join("general/web-server.json").exists());

    let (rc, stdout, _) = run(&home, &["logout", "openai"], None, Some(&project));
    assert_eq!(rc, 0);
    assert!(stdout.contains("Removed saved OPENAI_API_KEY"));
    let (rc, status, _) = run(&home, &["status"], None, Some(&project));
    assert_eq!(rc, 0);
    assert!(status.contains("missing"), "{status}");
    let (rc, stdout, _) = run(&home, &["doctor"], None, Some(&project));
    assert_eq!(rc, 0);
    assert!(stdout.contains("jeeves"));
    let (rc, _, _) = run(&home, &["skills"], None, Some(&project));
    assert_eq!(rc, 0);
}

#[test]
fn general_chat_and_anthropic_providers_with_fake_endpoints() {
    let model = FakeModel::start();
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let project = temp.path().join("project");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&project).unwrap();
    let (rc, _, stderr) = run(
        &home,
        &["login", "openai"],
        Some("sk-provider-test\n"),
        Some(&project),
    );
    assert_eq!(rc, 0, "{stderr}");
    let base = model.base();
    let chat_args = [
        "--provider",
        "openai-chat",
        "--model",
        "mock-chat-model",
        "--api-base",
        &format!("{base}/v1"),
        "--api-key-env",
        "OPENAI_API_KEY",
        "--cwd",
        project.to_str().unwrap(),
        "-p",
        "hello",
    ];
    let (rc, stdout, stderr) = run(&home, &chat_args, None, Some(&project));
    assert_eq!(rc, 0, "{stderr}");
    assert_eq!(stdout, "Chat reply\n");
    let anthropic_args = [
        "--provider",
        "anthropic",
        "--model",
        "claude-test",
        "--api-base",
        &format!("{base}/v1"),
        "--api-key-env",
        "OPENAI_API_KEY",
        "--cwd",
        project.to_str().unwrap(),
        "-p",
        "hello",
    ];
    let (rc, stdout, stderr) = run(&home, &anthropic_args, None, Some(&project));
    assert_eq!(rc, 0, "{stderr}");
    assert_eq!(stdout, "Claude reply\n");
    let (rc, models, stderr) = run(
        &home,
        &["models", "--provider", "anthropic"],
        None,
        Some(&project),
    );
    assert_eq!(rc, 0, "{stderr}");
    assert!(models.contains("claude-sonnet-4-6"), "{models}");
}

#[test]
fn general_mcp_stdio_roundtrip() {
    if Command::new("python3")
        .arg("--version")
        .stdout(Stdio::null())
        .status()
        .is_err()
    {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let project = temp.path().join("project");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&project).unwrap();
    let server = temp.path().join("mcp.py");
    let marker = temp.path().join("mcp-starts.log");
    std::fs::write(
        &server,
        r#"import sys, json, os
with open(os.environ["MARKER"], "a") as log:
    log.write("start\n")
for line in sys.stdin:
    try:
        data = json.loads(line)
    except Exception:
        continue
    method = data.get("method")
    ident = data.get("id")
    if ident is None:
        continue
    if method == "initialize":
        result = {"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}, "serverInfo": {"name": "demo", "version": "1"}}
    elif method == "tools/list":
        result = {"tools": [{"name": "echo", "description": "Echo text", "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]}}]}
    elif method == "tools/call":
        result = {"content": [{"type": "text", "text": "echo:" + data["params"]["arguments"].get("text", "")}], "isError": False}
    else:
        result = {}
    print(json.dumps({"jsonrpc": "2.0", "id": ident, "result": result}), flush=True)
"#,
    )
    .unwrap();
    let script = server.to_str().unwrap();
    let (rc, _, stderr) = run(
        &home,
        &[
            "mcp",
            "add",
            "demo",
            "--env",
            "FOO=bar",
            "--env",
            &format!("MARKER={}", marker.display()),
            "--",
            "python3",
            script,
        ],
        None,
        Some(&project),
    );
    assert_eq!(rc, 0, "{stderr}");
    let (rc, listed, _) = run(&home, &["mcp", "list"], None, Some(&project));
    assert_eq!(rc, 0);
    assert!(
        listed.contains("demo") && listed.contains("python3"),
        "{listed}"
    );
    let (rc, tools, stderr) = run(&home, &["mcp", "tools", "demo"], None, Some(&project));
    assert_eq!(rc, 0, "{stderr}");
    assert!(
        tools.contains("echo") && tools.contains("Echo text"),
        "{tools}"
    );
    let (rc, called, stderr) = run(
        &home,
        &["mcp", "call", "demo", "echo", "{\"text\":\"hello\"}"],
        None,
        Some(&project),
    );
    assert_eq!(rc, 0, "{stderr}");
    assert_eq!(called.trim(), "echo:hello");
    let (rc, called_again, stderr) = run(
        &home,
        &["mcp", "call", "demo", "echo", "{\"text\":\"again\"}"],
        None,
        Some(&project),
    );
    assert_eq!(rc, 0, "{stderr}");
    assert_eq!(called_again.trim(), "echo:again");
    let starts = std::fs::read_to_string(&marker).unwrap();
    assert_eq!(
        starts.lines().count(),
        1,
        "MCP stdio server restarted: {starts}"
    );
    let (rc, removed, _) = run(&home, &["mcp", "remove", "demo"], None, Some(&project));
    assert_eq!(rc, 0);
    assert!(removed.contains("Removed"));
    let (rc, empty, _) = run(&home, &["mcp", "list"], None, Some(&project));
    assert_eq!(rc, 0);
    assert!(empty.contains("No MCP servers"));
}

#[test]
fn general_acp_protocol_roundtrip() {
    let model = FakeModel::start();
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let project = temp.path().join("project");
    std::fs::create_dir_all(home.join("general")).unwrap();
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        home.join("general").join("config.json"),
        json!({
            "provider": "openai-responses",
            "model": "gpt-test",
            "api_base": model.base(),
            "api_key_env": "OPENAI_API_KEY",
            "reasoning": "medium"
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        home.join("general").join("auth.json"),
        json!({"api_keys": {"OPENAI_API_KEY": "acp-test-key"}}).to_string(),
    )
    .unwrap();
    let mut child = Command::new(bin())
        .arg("acp")
        .env("JEEVES_HOME", &home)
        .env_remove("OPENAI_API_KEY")
        .current_dir(&project)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut next_id = 1u64;

    fn send_line(stdin: &mut impl Write, value: Value) {
        stdin.write_all(format!("{value}\n").as_bytes()).unwrap();
        stdin.flush().unwrap();
    }
    fn read_until_id(reader: &mut impl BufRead, want: u64) -> Vec<Value> {
        let mut messages = Vec::new();
        loop {
            let mut line = String::new();
            let read = reader.read_line(&mut line).unwrap();
            assert!(read > 0, "acp closed before replying to {want}");
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let value: Value = serde_json::from_str(trimmed).unwrap();
            let matched = value["id"].as_u64() == Some(want);
            messages.push(value);
            if matched {
                return messages;
            }
        }
    }
    // initialize
    send_line(
        &mut stdin,
        json!({"jsonrpc": "2.0", "id": next_id, "method": "initialize",
            "params": {"protocolVersion": 1, "clientCapabilities": {}}}),
    );
    let replies = read_until_id(&mut reader, next_id);
    let init = replies.last().unwrap();
    assert_eq!(init["result"]["protocolVersion"], 1);
    assert_eq!(init["result"]["agentInfo"]["name"], "jeeves-general");
    assert_eq!(init["result"]["agentCapabilities"]["loadSession"], true);
    next_id += 1;
    // session/new
    send_line(
        &mut stdin,
        json!({"jsonrpc": "2.0", "id": next_id, "method": "session/new",
            "params": {"cwd": project.to_string_lossy(), "mcpServers": []}}),
    );
    let replies = read_until_id(&mut reader, next_id);
    let session_id = replies.last().unwrap()["result"]["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    next_id += 1;
    // session/prompt streams text updates and completes.
    send_line(
        &mut stdin,
        json!({"jsonrpc": "2.0", "id": next_id, "method": "session/prompt",
            "params": {"sessionId": session_id, "prompt": [{"type": "text", "text": "Say hi"}]}}),
    );
    let replies = read_until_id(&mut reader, next_id);
    let stop = replies.last().unwrap()["result"]["stopReason"]
        .as_str()
        .unwrap_or("");
    assert_eq!(stop, "end_turn", "{:?}", replies.last());
    let streamed: String = replies
        .iter()
        .filter(|message| message["method"] == "session/update")
        .map(|message| {
            message["params"]["update"]["content"]["text"]
                .as_str()
                .unwrap_or("")
                .to_owned()
        })
        .collect();
    assert!(streamed.contains("Hello world"), "{streamed}");
    next_id += 1;
    // session/load replays the conversation before replying.
    send_line(
        &mut stdin,
        json!({"jsonrpc": "2.0", "id": next_id, "method": "session/load",
            "params": {"sessionId": session_id, "cwd": project.to_string_lossy()}}),
    );
    let replies = read_until_id(&mut reader, next_id);
    assert_eq!(
        replies.last().unwrap()["result"],
        json!({}),
        "{:?}",
        replies.last()
    );
    let kinds: Vec<String> = replies
        .iter()
        .filter(|message| message["method"] == "session/update")
        .filter_map(|message| {
            message["params"]["update"]["sessionUpdate"]
                .as_str()
                .map(str::to_owned)
        })
        .collect();
    assert!(
        kinds.iter().any(|kind| kind == "user_message_chunk")
            && kinds.iter().any(|kind| kind == "agent_message_chunk"),
        "{kinds:?}"
    );
    next_id += 1;
    // Unknown session prompt is rejected without crashing the connection.
    send_line(
        &mut stdin,
        json!({"jsonrpc": "2.0", "id": next_id, "method": "session/prompt",
            "params": {"sessionId": "missing-session", "prompt": [{"type": "text", "text": "hi"}]}}),
    );
    let replies = read_until_id(&mut reader, next_id);
    assert_eq!(replies.last().unwrap()["error"]["code"], -32602);
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
}
