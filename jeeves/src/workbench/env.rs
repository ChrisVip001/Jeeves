//! General exposes one bash action. The session selects its process boundary.
use jeeves_kernel::{Action, Call, Dispatch, Environment, Observation};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crate::workbench::CommandOutcome;
use crate::workbench::hooks::{self, Hooks};
use crate::workbench::usage::TurnStatus;
use crate::workbench::{GeneralEvent, Interrupt, Journal};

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

pub struct GeneralEnv {
    pub(crate) journal: Journal,
    pub(crate) journal_error: Option<String>,
    interrupt: Arc<Interrupt>,
    cwd: PathBuf,
    events: EventSink,
    outputs: PathBuf,
    shell: crate::workbench::ShellMode,
    no_repository: bool,
    hooks: Hooks,
    turn_status: Option<TurnStatus>,
    pub(super) confirm_all: bool,
    pub(super) awaiting_user: bool,
    deny_commands: Vec<String>,
    allow_commands: Vec<String>,
    safety_home: PathBuf,
    approved: BTreeSet<String>,
    unattended: bool,
}

#[derive(Clone, Copy)]
struct CallSpec<'a> {
    command: &'a str,
    timeout: Duration,
    background: bool,
}

fn parse_spec(args: &Value) -> Option<CallSpec<'_>> {
    let object = args.as_object()?;
    if object.keys().any(|k| {
        !matches!(
            k.as_str(),
            "command" | "timeout_s" | "confirm" | "background"
        )
    }) {
        return None;
    }
    if object.get("confirm").is_some_and(|x| !x.is_boolean())
        || object.get("background").is_some_and(|x| !x.is_boolean())
    {
        return None;
    }
    let command = object.get("command")?.as_str()?;
    if command.trim().is_empty() || command.contains('\0') {
        return None;
    }
    let timeout = match object.get("timeout_s") {
        None | Some(Value::Null) => 60,
        Some(value) => value
            .as_u64()
            .filter(|seconds| (1..=86_400).contains(seconds))?,
    };
    Some(CallSpec {
        command,
        timeout: Duration::from_secs(timeout),
        background: object.get("background").and_then(Value::as_bool) == Some(true),
    })
}

fn parse_call(args: &Value) -> Option<(&str, Duration)> {
    let spec = parse_spec(args)?;
    Some((spec.command, spec.timeout))
}

impl GeneralEnv {
    /// The model-visible receipt keeps its existing format. Only the exact
    /// successful log header is a recovery marker. A failed command, an
    /// unlogged hook addition or a lost log must keep its entire preview.
    pub(crate) fn recoverable(outputs: &std::path::Path, receipt: &str) -> bool {
        static HEADER: std::sync::LazyLock<String> =
            std::sync::LazyLock::new(|| format!("{}\nfull log: ", CommandOutcome::Exit(0)));
        let Some((name, content)) = receipt
            .strip_prefix(HEADER.as_str())
            .and_then(|s| s.split_once('\n'))
        else {
            return false;
        };
        if content.contains("\n[post_bash] ") {
            return false;
        }
        let path = std::path::Path::new(name);
        let Some(file) = path.file_name() else {
            return false;
        };
        if !path.parent().is_some_and(|parent| {
            parent == outputs || parent == std::path::Path::new("$JEEVES_OUTPUTS")
        }) {
            return false;
        }
        outputs
            .join(file)
            .symlink_metadata()
            .is_ok_and(|m| m.is_file())
    }

    pub fn new(
        cwd: PathBuf,
        events: EventSink,
        outputs: PathBuf,
        journal: Journal,
        interrupt: Arc<Interrupt>,
    ) -> Self {
        Self {
            journal,
            interrupt,
            journal_error: None,
            cwd,
            events,
            outputs,
            shell: crate::workbench::ShellMode::Native,
            no_repository: false,
            hooks: Hooks::default(),
            turn_status: None,
            confirm_all: false,
            awaiting_user: false,
            deny_commands: Vec::new(),
            allow_commands: Vec::new(),
            safety_home: PathBuf::new(),
            approved: BTreeSet::new(),
            unattended: false,
        }
    }

    pub fn with_shell(
        mut self,
        shell: crate::workbench::ShellMode,
        hooks: Hooks,
        no_repository: bool,
    ) -> Self {
        self.no_repository = no_repository;
        self.shell = shell;
        self.hooks = hooks;
        self
    }

    pub(super) fn with_turn_status(mut self, status: TurnStatus) -> Self {
        self.turn_status = Some(status);
        self
    }

    fn jobs_dir(&self) -> PathBuf {
        self.outputs
            .parent()
            .map_or_else(|| self.outputs.join("jobs"), |parent| parent.join("jobs"))
    }

    pub(super) fn with_safety(mut self, home: PathBuf, deny: Vec<String>) -> Self {
        self.deny_commands = deny;
        self.safety_home = home;
        self
    }

    pub(super) fn with_approved(mut self, approved: BTreeSet<String>) -> Self {
        self.approved = approved;
        self
    }

    pub(super) fn with_allow_rules(mut self, rules: Vec<String>) -> Self {
        self.allow_commands = rules;
        self
    }

    pub(super) fn with_unattended(mut self, unattended: bool) -> Self {
        self.unattended = unattended;
        self
    }

    async fn execute(
        &self,
        id: &str,
        command: &str,
        timeout: Duration,
    ) -> io::Result<(CommandOutcome, String, Duration)> {
        std::fs::create_dir_all(&self.outputs)?;
        let file = tempfile::Builder::new()
            .prefix("cmd-")
            .suffix(".log")
            .tempfile_in(&self.outputs)?;
        let (mut log, path) = file.keep().map_err(|e| e.error)?;
        let turn_status = self
            .turn_status
            .as_ref()
            .map(|status| status.snapshot().to_string());
        let (mut process, _scratch) = match self.shell {
            crate::workbench::ShellMode::Container => (
                crate::workbench::shell::container_command(
                    &self.cwd,
                    command,
                    &self.outputs,
                    turn_status.as_deref(),
                )
                .await?,
                None,
            ),
            _ => {
                let restricted = (self.shell == crate::workbench::ShellMode::Isolated)
                    .then_some(self.outputs.as_path());
                crate::workbench::shell::session_command(&self.cwd, command, restricted).await?
            }
        };
        if self.shell != crate::workbench::ShellMode::Container {
            process.env("JEEVES_OUTPUTS", &self.outputs);
        }
        if self.shell == crate::workbench::ShellMode::Native {
            process.env("JEEVES_JOBS", self.jobs_dir());
        }
        if self.shell != crate::workbench::ShellMode::Container
            && let Some(status) = &self.turn_status
        {
            process.env("JEEVES_TURN_STATUS", status.snapshot().to_string());
        }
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
        let mut written = 0;
        let mut stderr: Option<std::ops::Range<u64>> = None;
        // Match the command timeout boundary. Login PATH discovery, hooks
        // and rendering the log are not the program's running time.
        let started = std::time::Instant::now();
        let exit = jeeves_digital::run_piped(process, None, timeout, |stream, bytes| {
            log.write_all(bytes)?;
            let end = written + bytes.len() as u64;
            if stream == "stderr" {
                let start = stderr
                    .as_ref()
                    .filter(|r| r.end == written)
                    .map_or(written, |r| r.start);
                stderr = Some(start..end);
            }
            written = end;
            emit(stream, bytes);
            Ok(())
        })
        .await;
        let elapsed = started.elapsed();
        emit("stdout", &[]);
        emit("stderr", &[]);
        let status = match exit {
            // Preserve the existing bash wire value for signal termination.
            Ok(exit) => CommandOutcome::Exit(exit.code().unwrap_or(-1).into()),
            Err(e) if e.kind() == io::ErrorKind::TimedOut => {
                CommandOutcome::TimedOut(timeout.as_secs())
            }
            Err(e) => return Err(e),
        };
        log.flush()?;
        // The same reference works in both shells, independently of the host path.
        let reference = PathBuf::from("$JEEVES_OUTPUTS").join(path.file_name().expect("named log"));
        let preview = jeeves_digital::preview_log(
            &mut log,
            &reference,
            jeeves_kernel::context::OLD_OUTPUT_LIMIT - status.to_string().len() - 1,
            status.succeeded() && self.hooks.post_bash.trim().is_empty(),
            stderr,
        )?;
        Ok((status, preview, elapsed))
    }

    async fn run_call(
        &self,
        id: &str,
        command: &str,
        timeout: Duration,
    ) -> io::Result<(CommandOutcome, String, Duration)> {
        if !self.hooks.pre_bash.trim().is_empty() {
            let event = hooks::event(
                "pre_bash",
                json!({"command": command, "cwd": self.cwd.to_string_lossy()}),
            );
            let blocked =
                match hooks::run(&self.hooks.pre_bash, "pre_bash", &event, &self.cwd).await {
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
                return Ok((CommandOutcome::Blocked, output, Duration::ZERO));
            }
        }
        let (outcome, mut visible, elapsed) = self.execute(id, command, timeout).await?;
        if !self.hooks.post_bash.trim().is_empty() {
            let event = hooks::event(
                "post_bash",
                json!({
                    "command": command,
                    "status": outcome.to_string(),
                    "ok": outcome.succeeded(),
                    "output": visible,
                    "cwd": self.cwd.to_string_lossy()
                }),
            );
            if let Ok((_success, hook_output)) =
                hooks::run(&self.hooks.post_bash, "post_bash", &event, &self.cwd).await
                && !hook_output.trim().is_empty()
            {
                visible.push_str(&format!("\n[post_bash] {}", hook_output.trim()));
            }
        }
        Ok((outcome, visible, elapsed))
    }

    // Publish the intent before starting hooks or a process. A cancelled
    // future or failed log write must never yield a successful observation.
    async fn recorded_call(&mut self, call: &Call) -> Option<Observation> {
        let spec = parse_spec(&call.arguments)?;
        let command = spec.command;
        let timeout = spec.timeout;
        if spec.background && self.shell != crate::workbench::ShellMode::Native {
            return Some(Observation {
                id: call.id.clone(),
                output: "Refused: background jobs require the native shell.".into(),
            });
        }
        if let Err(error) = self.journal.begin(&call.id, command) {
            self.journal_error = Some(error.to_string());
            return None;
        }
        self.events.emit(GeneralEvent::ToolStart {
            id: call.id.clone(),
            command: command.into(),
        });
        // ToolStart listeners may synchronously request cancellation.
        if self.interrupt.fired() {
            return None;
        }
        let (outcome, visible, elapsed) = if spec.background {
            match super::jobs::spawn(&self.outputs, &self.cwd, command).await {
                Ok(job) => {
                    let id = job["id"].as_str().unwrap_or("");
                    let visible = format!(
                        "id: {id}\nStarted background job. This receipt is not task completion; use `\"$JEEVES_EXECUTABLE\" job list|status {id}|logs {id}|wait {id} [--timeout_s N]|kill {id}` to inspect or stop it."
                    );
                    (CommandOutcome::Background, visible, Duration::ZERO)
                }
                Err(error) => (
                    CommandOutcome::Exit(1),
                    format!("Could not start background job: {error}"),
                    Duration::ZERO,
                ),
            }
        } else {
            match self.run_call(&call.id, command, timeout).await {
                Ok(result) => result,
                Err(error) => {
                    self.events.emit(GeneralEvent::ToolEnd {
                        id: call.id.clone(),
                        ok: false,
                        status: "unconfirmed".into(),
                        output: format!("Command or output recording failed: {error}"),
                    });
                    return None;
                }
            }
        };
        if let Some(turn) = &self.turn_status {
            turn.record_outcome(&outcome, &visible);
        }
        let status = outcome.to_string();
        let mut output = if outcome == CommandOutcome::Blocked {
            visible.clone()
        } else {
            format!("{status}\n{visible}")
        };
        // Record once with the observation. Replaying history never re-times
        // a command or changes its original output, hook payload or exit code.
        if matches!(outcome, CommandOutcome::Exit(_)) && elapsed.as_secs() > 0 {
            output.push_str(&format!("\n[elapsed {:.1}s]", elapsed.as_secs_f64()));
        }
        if let Err(error) = self.journal.observed(&call.id, &output, outcome) {
            self.journal_error = Some(error.to_string());
            return None;
        }
        self.events.emit(GeneralEvent::ToolEnd {
            id: call.id.clone(),
            ok: outcome.succeeded(),
            status,
            output: visible,
        });
        Some(Observation {
            id: call.id.clone(),
            output,
        })
    }
}

impl Environment for GeneralEnv {
    fn action(&self) -> Option<Action> {
        Some(Action {
            name: "bash".to_owned(),
            description: format!(
                "Run bash in {}{} {}. Calls in one reply run in order in fresh shells; batch independent read-only calls.",
                self.cwd.display(),
                if self.no_repository {
                    " (no Git repository at turn start)"
                } else {
                    ""
                },
                match self.shell {
                    crate::workbench::ShellMode::Native => "with the user's permissions",
                    crate::workbench::ShellMode::Isolated =>
                        "inside the workspace sandbox without network access",
                    crate::workbench::ShellMode::Container =>
                        "inside an explicit container with only the workspace mounted and no network",
                },
            ),
            parameters: json!({
                "type": "object",
                "properties": {
                    "command": {"type":"string","minLength":1},
                    "background": {"type":"boolean","description":"Start a managed background job for a long-running command and return immediately with a job id. Use the job command through bash to inspect logs, wait or stop it."},
                    "decision": {
                        "type":"object","description":"Instead of a command, use alone for a blocking question or review. Include the proposal in prompt. Options only for clarify.",
                        "properties":{
                            "kind":{"type":"string","enum":["clarify","review"]},
                            "prompt":{"type":"string","minLength":1,"maxLength":16384},
                            "options":{"type":"array","maxItems":8,"items":{"type":"string","maxLength":512}}
                        },"required":["kind","prompt"],"additionalProperties":false
                    },
                    "timeout_s": {"type":"integer","minimum":1,"maximum":86400,"description":"timeout in seconds (default 60; set higher for long tests or builds)"}
                },
                "additionalProperties": false
            }),
        })
    }

    fn accepts(&self, arguments: &Value) -> bool {
        parse_call(arguments).is_some() || super::decision::question(arguments).is_some()
    }

    fn argument_error(&self) -> Option<&'static str> {
        Some(
            "Not executed: expected command with optional timeout_s (1 to 86400) and background, or decision alone.",
        )
    }

    async fn dispatch(&mut self, calls: &[Call]) -> Dispatch {
        if calls
            .iter()
            .any(|call| call.name != "bash" || !self.accepts(&call.arguments))
        {
            return Dispatch::Cancelled;
        }
        if calls.len() > 1 && calls.iter().any(|c| c.arguments.get("decision").is_some()) {
            return Dispatch::Complete(
                calls
                    .iter()
                    .map(|c| Observation {
                        id: c.id.clone(),
                        output: "Nothing executed. Request one decision alone.".into(),
                    })
                    .collect(),
            );
        }
        if let Some(reason) = calls.iter().find_map(|call| {
            call.arguments["command"].as_str().and_then(|command| {
                super::decision::blocked_command(command, &self.deny_commands, &self.safety_home)
            })
        }) {
            return Dispatch::Complete(
                calls
                    .iter()
                    .map(|call| Observation {
                        id: call.id.clone(),
                        output: reason.clone(),
                    })
                    .collect(),
            );
        }
        if calls.len() == 1 && super::decision::question(&calls[0].arguments).is_some() {
            if self.unattended {
                return Dispatch::Complete(vec![Observation {
                    id: calls[0].id.clone(),
                    output: "Not asked (unattended): this session has no human to answer. Continue with a stated assumption, or stop and report what is missing.".into(),
                }]);
            }
            self.awaiting_user = true;
            return Dispatch::Pending;
        }
        if let Some(ask) = super::decision::approval_ask(
            calls,
            self.confirm_all,
            &self.cwd,
            &self.approved,
            &self.allow_commands,
        ) {
            if self.unattended {
                let category = ask.kind.map(|kind| kind.as_str()).unwrap_or("every_group");
                let reason = format!(
                    "Not executed (unattended): {category} action needs human approval, but this session has no human. No command in this group ran. Request: {}",
                    ask.prompt
                );
                for call in calls {
                    let command = call.arguments["command"].as_str().unwrap_or("").to_owned();
                    self.events.emit(GeneralEvent::ToolStart {
                        id: call.id.clone(),
                        command,
                    });
                    self.events.emit(GeneralEvent::ToolEnd {
                        id: call.id.clone(),
                        ok: false,
                        status: "declined".into(),
                        output: reason.clone(),
                    });
                }
                return Dispatch::Complete(
                    calls
                        .iter()
                        .map(|call| Observation {
                            id: call.id.clone(),
                            output: reason.clone(),
                        })
                        .collect(),
                );
            }
            self.awaiting_user = true;
            return Dispatch::Pending;
        }
        self.run_commands(calls).await
    }
}

impl GeneralEnv {
    pub(super) async fn run_commands(&mut self, calls: &[Call]) -> Dispatch {
        let mut results = Vec::with_capacity(calls.len());
        for call in calls {
            if self.interrupt.fired() {
                return if results.is_empty() {
                    Dispatch::Cancelled
                } else {
                    Dispatch::Pending
                };
            }
            let Some(receipt) = self.recorded_call(call).await else {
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
            Journal::new(root.join("session.json"), 0, "test"),
            Arc::default(),
        )
    }
    #[test]
    fn action_description_mentions_batching_and_stays_compact() {
        let dir = tempfile::tempdir().unwrap();
        let environment = env(dir.path());
        let action = Environment::action(&environment).unwrap();
        assert!(
            action
                .description
                .contains("fresh shells; batch independent read-only calls.")
        );
        let suffix = action
            .description
            .split_once("with the user's permissions. ")
            .unwrap()
            .1;
        assert_eq!(suffix.chars().count(), 83);
        assert!(environment.argument_error().unwrap().contains("background"));
    }

    #[tokio::test]
    async fn background_call_returns_a_job_handle_and_records_real_completion() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("outputs")).unwrap();
        let mut environment = env(root);
        let call = Call {
            id: "bg".into(),
            name: "bash".into(),
            arguments: json!({"command":"printf bg-ok; sleep 0.05","background":true}),
        };
        let Dispatch::Complete(observations) = environment.dispatch(&[call]).await else {
            panic!("background dispatch should complete with a handle");
        };
        let output = &observations[0].output;
        assert!(
            output.contains("Started background job") && output.contains("not task completion"),
            "{output}"
        );
        let id = output
            .lines()
            .find_map(|line| line.strip_prefix("id: "))
            .unwrap();
        let waited = crate::workbench::jobs::wait_from(&root.join("outputs"), id, 5)
            .await
            .unwrap();
        assert_eq!(waited["state"], "exited", "{waited}");
        assert_eq!(waited["exit_code"], 0);
        let logs = crate::workbench::jobs::logs_from(&root.join("outputs"), id, 4096)
            .await
            .unwrap();
        assert_eq!(logs, "bg-ok");
    }

    #[test]
    fn reject_unrecognized_execution_options_before_any_side_effects() {
        for args in [
            json!({"command":"pwd","cwd":"elsewhere"}),
            json!({"command":"true","timeout_s":0}),
            json!({"command":"true","timeout_s":86401}),
            json!({"command":"true","timeout_s":"1"}),
        ] {
            assert!(parse_call(&args).is_none());
        }
        assert_eq!(
            parse_call(&json!({"command":"pwd","timeout_s":86400})),
            Some(("pwd", Duration::from_secs(86400)))
        );
        assert_eq!(
            parse_call(&json!({"command":"pwd"})),
            Some(("pwd", Duration::from_secs(60)))
        );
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

    #[test]
    fn only_existing_success_logs_back_a_projected_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = root.join("cmd-one.log");
        let text = format!(
            "{}\nfull log: {}\ntext",
            CommandOutcome::Exit(0),
            path.display()
        );
        assert!(!GeneralEnv::recoverable(root, &text));
        fs::write(&path, "text").unwrap();
        assert!(GeneralEnv::recoverable(root, &text));
        let portable = text.replace(&root.display().to_string(), "$JEEVES_OUTPUTS");
        assert!(GeneralEnv::recoverable(root, &portable));
        assert!(!GeneralEnv::recoverable(
            root,
            &portable.replace("exit 0", "exit 1")
        ));
        assert!(!GeneralEnv::recoverable(
            root,
            &format!("{text}\n[post_bash] extra")
        ));
        assert!(!GeneralEnv::recoverable(
            root,
            &portable.replace("$JEEVES_OUTPUTS", "..")
        ));
        std::os::unix::fs::symlink(&path, root.join("link")).unwrap();
        assert!(!GeneralEnv::recoverable(
            root,
            &portable.replace("cmd-one.log", "link")
        ));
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
            let (status, preview, _) = env(root)
                .execute("same-id", &script, Duration::from_secs(10))
                .await
                .unwrap();
            assert_eq!(status, CommandOutcome::Exit(0));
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
            let path = root
                .join("outputs")
                .join(path.strip_prefix("$JEEVES_OUTPUTS").unwrap());
            assert_eq!(fs::metadata(&path).unwrap().len(), 4_194_304);
            paths.push(path);
        }
        let (_, edge, _) = env(root)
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
        let _ = crate::workbench::shell::command(dir.path(), "true").await;
        let (status, _, _) = tokio::time::timeout(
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
        assert!(matches!(status, CommandOutcome::TimedOut(_)));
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
    #[tokio::test]
    async fn unattended_critical_group_is_refused_without_execution() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("outputs")).unwrap();
        let mut environment = env(root).with_unattended(true);
        let call = Call {
            id: "critical".into(),
            name: "bash".into(),
            arguments: json!({"command": "printf x >> marker; git push origin main"}),
        };
        let Dispatch::Complete(observations) = environment.dispatch(&[call]).await else {
            panic!("unattended critical action should not wait for a human");
        };
        assert!(
            observations[0].output.contains("unattended"),
            "{:?}",
            observations[0].output
        );
        assert!(observations[0].output.contains("git push origin"));
        assert!(!root.join("marker").exists());

        let local = Call {
            id: "local".into(),
            name: "bash".into(),
            arguments: json!({"command": "printf ok > local.txt"}),
        };
        let Dispatch::Complete(observations) = environment.dispatch(&[local]).await else {
            panic!("local work should run unattended");
        };
        assert!(!observations[0].output.contains("unattended"));
        assert_eq!(fs::read_to_string(root.join("local.txt")).unwrap(), "ok");
    }

    #[tokio::test]
    async fn allow_rules_skip_approval_but_deny_rules_still_refuse() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("outputs")).unwrap();
        let mut environment = env(root)
            .with_allow_rules(vec!["printf safe".to_owned()])
            .with_safety(root.to_path_buf(), vec!["git push".to_owned()]);
        let allowed = Call {
            id: "allowed".into(),
            name: "bash".into(),
            arguments: json!({"command": "printf safe > allowed.txt; git push origin main"}),
        };
        // Compound commands never match a prefix allow rule.
        assert!(matches!(
            environment.dispatch(&[allowed]).await,
            Dispatch::Pending
        ));

        let allowed = Call {
            id: "allowed".into(),
            name: "bash".into(),
            arguments: json!({"command": "printf safe"}),
        };
        let Dispatch::Complete(observations) = environment.dispatch(&[allowed]).await else {
            panic!("allowed prefix should run");
        };
        assert!(
            observations[0].output.contains("exit 0"),
            "{:?}",
            observations[0].output
        );

        let denied = Call {
            id: "denied".into(),
            name: "bash".into(),
            arguments: json!({"command": "git push origin main"}),
        };
        let Dispatch::Complete(observations) = environment.dispatch(&[denied]).await else {
            panic!("deny rules refuse without waiting");
        };
        assert!(observations[0].output.contains("explicit user deny rule"));
    }
}
