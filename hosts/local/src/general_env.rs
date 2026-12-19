//! General exposes one bash action. The session selects its process boundary.
use agent_kernel::{Action, Call, Dispatch, Environment, Observation};
use serde_json::{Value, json};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crate::general::GeneralEvent;
use crate::general_hooks::{self, Hooks};

#[derive(Clone)]
pub struct EventSink(Arc<dyn Fn(GeneralEvent) + Send + Sync>);

impl EventSink {
    pub fn new(callback: Arc<dyn Fn(GeneralEvent) + Send + Sync>) -> Self {
        Self(callback)
    }
    pub fn emit(&self, event: GeneralEvent) {
        (self.0)(event);
    }
}

#[derive(Clone)]
pub struct GeneralEnv {
    cwd: PathBuf,
    events: EventSink,
    outputs: PathBuf,
    shell: agent_general::ShellMode,
    hooks: Hooks,
}

fn parse_call(args: &Value) -> Option<(&str, Duration)> {
    let object = args.as_object()?;
    let command = object.get("command")?.as_str()?;
    if command.trim().is_empty() || command.contains('\0') {
        return None;
    }
    let timeout = match object.get("timeout_s") {
        None | Some(Value::Null) => 120,
        Some(value) => value
            .as_u64()
            .filter(|seconds| (1..=86_400).contains(seconds))?
            .min(86_400),
    };
    Some((command, Duration::from_secs(timeout)))
}

impl GeneralEnv {
    pub fn new(cwd: PathBuf, events: EventSink, outputs: PathBuf) -> Self {
        Self {
            cwd,
            events,
            outputs,
            shell: agent_general::ShellMode::Native,
            hooks: Hooks::default(),
        }
    }

    pub fn with_shell(mut self, shell: agent_general::ShellMode, hooks: Hooks) -> Self {
        self.shell = shell;
        self.hooks = hooks;
        self
    }

    async fn execute(
        &self,
        id: &str,
        command: &str,
        timeout: Duration,
    ) -> io::Result<(String, String)> {
        std::fs::create_dir_all(&self.outputs)?;
        let file = tempfile::Builder::new()
            .prefix("cmd-")
            .suffix(".log")
            .tempfile_in(&self.outputs)?;
        let (mut log, path) = file.keep().map_err(|e| e.error)?;
        let restricted =
            (self.shell == agent_general::ShellMode::Isolated).then_some(self.outputs.as_path());
        let (mut process, _scratch) =
            crate::general_shell::session_command(&self.cwd, command, restricted).await?;
        process.env("JEEVES_OUTPUTS", &self.outputs);
        let mut pending = [Vec::new(), Vec::new()];
        let mut emit = |stream: &'static str, bytes: &[u8]| {
            let carry = &mut pending[usize::from(stream == "stderr")];
            carry.extend_from_slice(bytes);
            let end = match std::str::from_utf8(carry) {
                Err(e) if e.error_len().is_none() && !bytes.is_empty() => e.valid_up_to(),
                _ => carry.len(),
            };
            if end > 0 {
                self.events.emit(GeneralEvent::ToolOutput {
                    id: id.into(),
                    stream: stream.into(),
                    delta: String::from_utf8_lossy(&carry[..end]).into_owned(),
                });
                carry.drain(..end);
            }
        };
        let exit = agent_digital::run_piped(process, None, timeout, |stream, bytes| {
            log.write_all(bytes)?;
            emit(stream, bytes);
            Ok(())
        })
        .await;
        emit("stdout", &[]);
        emit("stderr", &[]);
        let status = match exit {
            Ok(exit) => format!("exit {}", exit.code().unwrap_or(-1)),
            Err(e) if e.kind() == io::ErrorKind::TimedOut => {
                format!("timed out after {}s", timeout.as_secs())
            }
            Err(e) => return Err(e),
        };
        log.flush()?;
        let len = log.metadata()?.len();
        // Four bytes of overlap with each clipped edge keep the UTF-8
        // conversion lossless for valid text. Only the preview enters RAM.
        const EDGE: usize = 12_004;
        let mut buf = vec![0; len.min((2 * EDGE) as u64) as usize];
        log.rewind()?;
        if len > buf.len() as u64 {
            log.read_exact(&mut buf[..EDGE])?;
            log.seek(SeekFrom::End(-(EDGE as i64)))?;
            log.read_exact(&mut buf[EDGE..])?;
        } else {
            log.read_exact(&mut buf)?;
        }
        let text = String::from_utf8_lossy(&buf);
        // The projection includes the exit status. Even if an absolute path
        // is unusually long, the reference fits in the retained head.
        let reference = if path.as_os_str().len() > agent_context::OLD_OUTPUT_LIMIT / 3 {
            PathBuf::from("$JEEVES_OUTPUTS").join(path.file_name().expect("named log"))
        } else {
            path
        };
        let mut preview = agent_digital::preview_output(&text, &reference);
        if preview == text
            && status.len() + 1 + text.chars().count() > agent_context::OLD_OUTPUT_LIMIT
        {
            preview = format!("full log: {}\n{preview}", reference.display());
        }
        Ok((status, preview))
    }

    async fn run_call(&mut self, call: &Call) -> Option<Observation> {
        let (command, timeout) = parse_call(&call.arguments)?;
        self.events.emit(GeneralEvent::ToolStart {
            id: call.id.clone(),
            command: command.to_owned(),
        });
        if !self.hooks.pre_bash.trim().is_empty() {
            let event = general_hooks::event(
                "pre_bash",
                json!({"command": command, "cwd": self.cwd.to_string_lossy()}),
            );
            let blocked =
                match general_hooks::run(&self.hooks.pre_bash, "pre_bash", &event, &self.cwd).await
                {
                    Ok((true, _)) => None,
                    Ok((false, output)) => Some(output),
                    Err(error) => Some(error),
                };
            if let Some(reason) = blocked {
                let output = if reason.trim().is_empty() {
                    "Blocked by pre_bash hook.".to_owned()
                } else {
                    format!("Blocked by pre_bash hook: {}", reason.trim())
                };
                self.events.emit(GeneralEvent::ToolEnd {
                    id: call.id.clone(),
                    ok: false,
                    status: "blocked by hook".to_owned(),
                    output: output.clone(),
                });
                return Some(Observation {
                    id: call.id.clone(),
                    output,
                });
            }
        }
        let (status, mut visible) = match self.execute(&call.id, command, timeout).await {
            Ok(result) => result,
            Err(e) => {
                // A failed pipe or log write does not tell us which effects
                // already happened. Keep the pending group for human review.
                self.events.emit(GeneralEvent::ToolEnd {
                    id: call.id.clone(),
                    ok: false,
                    status: "unconfirmed".into(),
                    output: format!("Command or output recording failed: {e}"),
                });
                return None;
            }
        };
        let ok = status == "exit 0";
        if !self.hooks.post_bash.trim().is_empty() {
            let event = general_hooks::event(
                "post_bash",
                json!({
                    "command": command,
                    "status": status,
                    "ok": ok,
                    "output": visible,
                    "cwd": self.cwd.to_string_lossy()
                }),
            );
            if let Ok((_success, hook_output)) =
                general_hooks::run(&self.hooks.post_bash, "post_bash", &event, &self.cwd).await
                && !hook_output.trim().is_empty()
            {
                visible.push_str(&format!("\n[post_bash] {}", hook_output.trim()));
            }
        }
        let observation = format!("{status}\n{visible}");
        self.events.emit(GeneralEvent::ToolEnd {
            id: call.id.clone(),
            ok,
            status: status.clone(),
            output: visible,
        });
        Some(Observation {
            id: call.id.clone(),
            output: observation,
        })
    }
}

impl Environment for GeneralEnv {
    fn action(&self) -> Option<Action> {
        Some(Action {
            name: "bash".to_owned(),
            description: format!(
                "Run a bash command in {} {}. A reply can include multiple calls. They run in order, each returning its exit status and output. timeout_s defaults to 120.",
                self.cwd.display(),
                match self.shell {
                    agent_general::ShellMode::Native => "with the user's permissions",
                    agent_general::ShellMode::Isolated =>
                        "inside the workspace sandbox without network access",
                }
            ),
            parameters: json!({
                "type": "object",
                "properties": {
                    "command": {"type":"string","minLength":1},
                    "timeout_s": {"type":"integer","minimum":1,"maximum":86400,"description":"seconds before the command is killed"}
                },
                "required": ["command"],
                "additionalProperties": false
            }),
        })
    }

    fn accepts(&self, arguments: &Value) -> bool {
        parse_call(arguments).is_some()
    }

    fn argument_error(&self, _previous: &[Call]) -> Option<&'static str> {
        Some(
            "Not executed: expected a nonempty bash command and an optional timeout_s between 1 and 86400 seconds.",
        )
    }

    async fn dispatch(&mut self, calls: &[Call]) -> Dispatch {
        if calls
            .iter()
            .any(|call| call.name != "bash" || !self.accepts(&call.arguments))
        {
            return Dispatch::Cancelled;
        }
        let mut results = Vec::with_capacity(calls.len());
        for call in calls {
            let Some(receipt) = self.run_call(call).await else {
                return Dispatch::Pending;
            };
            results.push(receipt);
        }
        Dispatch::Complete(results)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    fn env(root: &std::path::Path) -> GeneralEnv {
        GeneralEnv::new(
            root.to_owned(),
            EventSink::new(Arc::new(|_| {})),
            root.join("outputs"),
        )
    }
    #[tokio::test]
    async fn native_shell_log_failure_stops_the_group_without_a_false_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("outputs"), "occupied").unwrap();
        let mut environment = env(root);
        let calls = ["a", "b"].map(|id| Call {
            id: id.into(),
            name: "bash".into(),
            arguments: json!({"command": "touch unexpected"}),
        });
        assert!(matches!(
            environment.dispatch(&calls).await,
            Dispatch::Pending
        ));
        assert!(!root.join("unexpected").exists());
        assert_eq!(fs::read(root.join("outputs")).unwrap(), b"occupied");
    }

    #[tokio::test]
    async fn native_shell_bounded_preview_retains_unique_full_logs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut paths = Vec::new();
        for content in ["A", "B"] {
            let script = format!(
                "test -d \"$JEEVES_OUTPUTS\" && head -c 4194304 /dev/zero | tr '\\000' {content}"
            );
            let (status, preview) = env(root)
                .execute("same-id", &script, Duration::from_secs(10))
                .await
                .unwrap();
            assert_eq!(status, "exit 0");
            assert!(preview.len() < 25_000);
            assert!(preview.ends_with(content));
            let path = PathBuf::from(
                preview
                    .lines()
                    .next()
                    .unwrap()
                    .strip_prefix("full log: ")
                    .unwrap(),
            );
            assert_eq!(fs::metadata(&path).unwrap().len(), 4_194_304);
            paths.push(path);
        }
        let (_, edge) = env(root)
            .execute("same-id", "printf '%1599s' x", Duration::from_secs(5))
            .await
            .unwrap();
        assert!(edge.starts_with("full log: "));
        assert_ne!(paths[0], paths[1]);
        assert_eq!(fs::read(&paths[0]).unwrap()[0], b'A');
        let bad = root.join("not-a-folder");
        fs::write(&bad, b"keep").unwrap();
        let mut test = env(root);
        test.outputs = bad;
        assert!(
            test.execute("bad", "touch should-not-exist", Duration::from_secs(1))
                .await
                .is_err()
        );
        assert!(!root.join("should-not-exist").exists());
    }

    #[tokio::test]
    async fn native_shell_timeout_includes_inherited_pipe_and_cancellation_stops_group() {
        let dir = tempfile::tempdir().unwrap();
        let env = env(dir.path());
        // Warm up the login profile before measuring the process lifetime.
        let _ = crate::general_shell::command(dir.path(), "true").await;
        let (status, _) = tokio::time::timeout(
            Duration::from_secs(2),
            env.execute(
                "t",
                "(sleep 0.7; touch leaked) & exit 0",
                Duration::from_millis(100),
            ),
        )
        .await
        .expect("reader remained open")
        .unwrap();
        assert!(status.contains("timed out"));
        let task = env.execute(
            "t",
            "(sleep 0.5; touch leaked2) & wait",
            Duration::from_secs(10),
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(100), task)
                .await
                .is_err()
        );
        tokio::time::sleep(Duration::from_millis(750)).await;
        assert!(!dir.path().join("leaked").exists());
        assert!(!dir.path().join("leaked2").exists());
    }
}
