//! End-to-end checks of the bare `jeeves` REPL: the real binary, a temporary home, and a local
//! fake Chat Completions endpoint, so the transcript stays the same whatever hosts the REPL.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

fn jeeves(home: &Path, extra_env: &[(&str, &str)]) -> Child {
    let mut command = Command::new(env!("CARGO_BIN_EXE_jeeves"));
    command
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("JEEVES_HOME", home.join("home"))
        .env("JEEVES_TEST_KEY", "test-key")
        .current_dir(home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for (key, value) in extra_env {
        command.env(key, value);
    }
    command.spawn().expect("spawn jeeves")
}

/// Reads stdout on a thread so the test can wait for a marker before typing the next line.
struct Transcript {
    chunks: Receiver<String>,
    seen: String,
}

impl Transcript {
    fn new(child: &mut Child) -> Self {
        let mut stdout = child.stdout.take().unwrap();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = stdout.read(&mut buf) {
                if n == 0
                    || tx
                        .send(String::from_utf8_lossy(&buf[..n]).into_owned())
                        .is_err()
                {
                    break;
                }
            }
        });
        Self {
            chunks: rx,
            seen: String::new(),
        }
    }

    fn wait_for(&mut self, marker: &str) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !self.seen.contains(marker) {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.chunks.recv_timeout(left) {
                Ok(chunk) => self.seen.push_str(&chunk),
                Err(_) => panic!("never saw {marker:?}; transcript so far:\n{}", self.seen),
            }
        }
    }

    fn finish(mut self) -> String {
        while let Ok(chunk) = self.chunks.recv_timeout(Duration::from_secs(30)) {
            self.seen.push_str(&chunk);
        }
        self.seen
    }
}

fn send(stdin: &mut ChildStdin, line: &str) {
    writeln!(stdin, "{line}").unwrap();
    stdin.flush().unwrap();
}

#[test]
fn repl_commands_keep_their_transcript() {
    let home = tempfile::tempdir().unwrap();
    let work = home.path().join("work");
    std::fs::create_dir(&work).unwrap();
    let mut child = jeeves(home.path(), &[]);
    let script = format!(
        "/model ls\n\
         /model add ds deepseek deepseek-chat --env JEEVES_TEST_KEY\n\
         /model ls\n\
         /model use ds\n\
         /route\n\
         /route auto\n\
         /route set fast ds\n\
         /route set slow ds\n\
         /route set fast nope\n\
         /goal ship the release\n\
         /goal clear\n\
         /memory\n\
         /memory release\n\
         /compact\n\
         /cwd {}\n\
         /cwd relative/path\n\
         /cwd clear\n\
         /model rm ds\n\
         /model rm ds\n\
         /bogus\n\
         /quit\n",
        work.display()
    );
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(script.as_bytes()).unwrap();
    drop(stdin);
    let mut out = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut out)
        .unwrap();
    assert!(child.wait().unwrap().success());

    for expected in [
        "No model is configured yet. Add one with /model add",
        "Saved ds (deepseek / deepseek-chat), now in effect. The key is stored in: env:JEEVES_TEST_KEY",
        " * ds ",
        "(* = in effect)",
        "Switched to ds (deepseek / deepseek-chat).",
        "Mode: fixed (",
        "fast       → (default chain)",
        "Switched to auto",
        "fast → ds (re-read every turn, effective immediately)",
        "There are only three tiers: fast / chat / reasoning.",
        "There is no model profile named 'nope'",
        "Goal set: ship the release\n(up to 5 automatic continuations",
        "Goal cleared (this session has no goal now).",
        "Memory is still empty.",
        "Memory about “release” is still empty.",
        "Nothing older to fold",
        "Deleted ds.",
        "There is no profile named ds.",
        "Unknown command /bogus. /help lists them.",
        "Bye.",
    ] {
        assert!(out.contains(expected), "missing {expected:?} in:\n{out}");
    }
    assert!(
        out.contains(&format!(
            "This turn's working directory is now {}",
            work.display()
        )),
        "{out}"
    );
    assert!(out.contains("'relative/path' must be an existing absolute path — nothing was set."));
    assert!(out.contains("Cleared this turn's working directory."));
}

/// A fake Chat Completions endpoint: the first streamed call asks for `write_file`, every later
/// streamed call (the one carrying the tool result) answers in text, and one-shot calls such
/// as titles or memory consolidation get a short plain reply.
fn fake_model() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || answer(stream));
        }
    });
    format!("http://{addr}/v1")
}

fn answer(mut stream: TcpStream) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut length = 0usize;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).unwrap_or(0) == 0 {
            return;
        }
        let header = header.trim_end();
        if header.is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body).unwrap();
    let body: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
    let streaming = body["stream"].as_bool().unwrap_or(false);
    let has_tool_result = body["messages"]
        .as_array()
        .is_some_and(|m| m.iter().any(|m| m["role"] == "tool"));
    let wants_tools = body["tools"].as_array().is_some_and(|t| !t.is_empty());

    let (content_type, payload) = if !streaming {
        (
            "application/json",
            r#"{"choices":[{"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":1}}"#.to_string(),
        )
    } else if wants_tools && !has_tool_result {
        let args =
            serde_json::json!({"path": "note.txt", "content": "hello from the fake model\n"})
                .to_string();
        let call = serde_json::json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":"write_file","arguments":args}}]}}]});
        (
            "text/event-stream",
            format!(
                "data: {call}\n\ndata: {}\n\ndata: [DONE]\n\n",
                r#"{"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":3,"completion_tokens":2}}"#
            ),
        )
    } else {
        (
            "text/event-stream",
            format!(
                "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
                r#"{"choices":[{"index":0,"delta":{"content":"All done."}}]}"#,
                r#"{"choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":3,"completion_tokens":2}}"#
            ),
        )
    };
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
}

fn approval_turn(answer: &str) -> (String, bool) {
    let home = tempfile::tempdir().unwrap();
    let work = home.path().join("work");
    std::fs::create_dir(&work).unwrap();
    let url = fake_model();
    let mut child = jeeves(
        home.path(),
        &[("JEEVES_WRITE", "1"), ("JEEVES_APPROVAL", "on-request")],
    );
    let mut transcript = Transcript::new(&mut child);
    let mut stdin = child.stdin.take().unwrap();
    send(
        &mut stdin,
        &format!(
            "/model add local ollama fake-model --url {url} --env JEEVES_TEST_KEY --no-vision"
        ),
    );
    transcript.wait_for("now in effect");
    send(&mut stdin, &format!("/cwd {}", work.display()));
    send(&mut stdin, "please write the note");
    transcript.wait_for("Run it?");
    send(&mut stdin, answer);
    transcript.wait_for("All done.");
    send(&mut stdin, "/quit");
    drop(stdin);
    let out = transcript.finish();
    assert!(child.wait().unwrap().success());
    (out, work.join("note.txt").exists())
}

#[test]
fn repl_turn_asks_before_writing_and_honours_yes() {
    let (out, written) = approval_turn("y");
    assert!(out.contains("…needs approval:"), "{out}");
    assert!(out.contains("…allowed"), "{out}");
    assert!(written, "the approved write should land:\n{out}");
}

#[test]
fn repl_turn_denied_write_leaves_no_file() {
    let (out, written) = approval_turn("n");
    assert!(out.contains("…denied"), "{out}");
    assert!(!written, "a denied write must not land:\n{out}");
}
