//! End-to-end checks of the bare `jeeves` REPL and the maintenance commands: the real binary,
//! a temporary home, one resident `jeeves runtime`, and a local fake Chat Completions endpoint.
//! Every client reaches the Runtime through `<home>/runtime.sock`.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

fn command(home: &Path, args: &[&str], extra_env: &[(&str, &str)]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_jeeves"));
    command
        .args(args)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("JEEVES_HOME", home.join("home"))
        .env("JEEVES_TEST_KEY", "test-key")
        .current_dir(home);
    for (key, value) in extra_env {
        command.env(key, value);
    }
    command
}

/// One resident `jeeves runtime` for a test; stopped with SIGTERM (its normal drain) on drop.
struct Resident {
    child: Child,
    socket: PathBuf,
}

impl Resident {
    fn start(home: &Path, extra_env: &[(&str, &str)]) -> Self {
        let mut env = vec![("JEEVES_OPS_TOKEN", "test-token"), ("JEEVES_PORT", "0")];
        env.extend_from_slice(extra_env);
        let child = command(home, &["runtime"], &env)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn jeeves runtime");
        let socket = home.join("home").join("runtime.sock");
        let deadline = Instant::now() + Duration::from_secs(60);
        while !Self::ready(&socket) {
            assert!(
                Instant::now() < deadline,
                "the Runtime never opened {}",
                socket.display()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        Self { child, socket }
    }
    fn ready(socket: &Path) -> bool {
        let probe = || -> std::io::Result<bool> {
            let mut stream = std::os::unix::net::UnixStream::connect(socket)?;
            stream.set_read_timeout(Some(Duration::from_secs(2)))?;
            writeln!(
                stream,
                r#"{{"jsonrpc":"2.0","id":1,"method":"config/read","params":{{}}}}"#
            )?;
            let mut response = String::new();
            BufReader::new(stream).read_line(&mut response)?;
            Ok(serde_json::from_str::<serde_json::Value>(&response)
                .is_ok_and(|reply| reply["id"] == 1 && reply["result"].is_object()))
        };
        probe().unwrap_or(false)
    }
}

impl Drop for Resident {
    fn drop(&mut self) {
        let _ = Command::new("kill")
            .args(["-TERM", &self.child.id().to_string()])
            .status();
        let deadline = Instant::now() + Duration::from_secs(60);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn repl(home: &Path) -> Child {
    command(home, &[], &[])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn jeeves")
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
    let _runtime = Resident::start(home.path(), &[]);
    let mut child = repl(home.path());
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
    let _runtime = Resident::start(home.path(), &[]);
    let mut child = repl(home.path());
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

#[test]
fn without_a_runtime_the_repl_says_how_to_start_one() {
    let home = tempfile::tempdir().unwrap();
    let out = command(home.path(), &[], &[])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("No Jeeves Runtime is running"), "{err}");
    assert!(err.contains("jeeves runtime"), "{err}");
    assert!(
        !home.path().join("home").join("state.db").exists(),
        "a client must not create the database itself"
    );
}

#[test]
fn the_runtime_socket_is_private_and_serves_several_clients_at_once() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    let runtime = Resident::start(home.path(), &[]);
    let mode = std::fs::metadata(&runtime.socket)
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600, "runtime.sock must be owner-only");

    let mut first = repl(home.path());
    let mut first_out = Transcript::new(&mut first);
    let mut first_in = first.stdin.take().unwrap();
    send(
        &mut first_in,
        "/model add ds deepseek deepseek-chat --env JEEVES_TEST_KEY",
    );
    first_out.wait_for("now in effect");

    let mut second = repl(home.path());
    let mut second_out = Transcript::new(&mut second);
    let mut second_in = second.stdin.take().unwrap();
    send(&mut second_in, "/model ls");
    second_out.wait_for("(* = in effect)");
    assert!(second_out.seen.contains(" * ds "), "{}", second_out.seen);

    send(&mut second_in, "/quit");
    drop(second_in);
    assert!(second.wait().unwrap().success());
    send(&mut first_in, "/model rm ds");
    first_out.wait_for("Deleted ds.");
    send(&mut first_in, "/quit");
    drop(first_in);
    assert!(first.wait().unwrap().success());
}

#[test]
fn maintenance_commands_go_through_the_runtime() {
    let home = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        let out = command(home.path(), args, &[])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };

    let (ok, _, err) = run(&["memory", "rebuild"]);
    assert!(!ok && err.contains("No Jeeves Runtime is running"), "{err}");

    let _runtime = Resident::start(home.path(), &[]);
    let (ok, out, err) = run(&["memory", "rebuild"]);
    assert!(ok, "{err}");
    assert!(out.contains("Memory library: 0 pages written, 0 pages left alone (edited by hand), 0 subjects have no facts left (pages kept)"), "{out}");
    assert!(out.contains("Catalog and change history are in "), "{out}");

    let (ok, out, err) = run(&["memory", "backfill"]);
    assert!(ok, "{err}");
    assert!(
        out.contains("Backfill done: 0 sessions, 0 turns, 0 rows."),
        "{out}"
    );

    let (ok, _, err) = run(&["memory", "bogus"]);
    assert!(
        !ok && err.contains("Unknown subcommand 'bogus'. Options: rebuild (default), backfill."),
        "{err}"
    );

    let (ok, out, err) = run(&["schedule", "history", "nightly"]);
    assert!(ok, "{err}");
    assert_eq!(out.trim(), "[]");

    let (ok, out, err) = run(&["schedule", "acknowledge", "nightly"]);
    assert!(ok, "{err}");
    assert_eq!(out.trim(), "No unsettled trigger for 'nightly'.");
}

#[test]
fn a_stale_socket_is_replaced_and_removed_on_stop() {
    let home = tempfile::tempdir().unwrap();
    let state = home.path().join("home");
    std::fs::create_dir_all(&state).unwrap();
    let stale = state.join("runtime.sock");
    drop(std::os::unix::net::UnixListener::bind(&stale).unwrap());
    assert!(stale.exists(), "a dead socket file is left behind");

    let runtime = Resident::start(home.path(), &[]);
    let socket = runtime.socket.clone();
    drop(runtime);
    assert!(!socket.exists(), "a stopped Runtime must remove its socket");
}
