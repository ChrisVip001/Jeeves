//! One local command interface with host-selected permissions.
mod environment;
mod helpers;
mod native;
pub use preview::overflow_preview;
mod preview;
mod shell;
mod workspace;
pub use shell::{Execution, Shell, run_piped};
pub use workspace::Workspace;

/// Bounded preview used by the General host for model observations while the full
/// command log stays at `log_path`. Keeps the head and tail of long output.
pub fn preview_output(output: &str, log_path: &std::path::Path) -> String {
    const LIMIT: usize = 24_000;
    if output.len() <= LIMIT {
        return output.to_owned();
    }
    let left = output.floor_char_boundary(LIMIT / 2);
    let right = output.ceil_char_boundary(output.len() - LIMIT / 2);
    format!(
        "full log: {}\n{}\n... output truncated ...\n{}",
        log_path.display(),
        &output[..left],
        &output[right..]
    )
}

#[cfg(test)]
mod preview_tests {
    #[test]
    fn unicode_preview_does_not_duplicate_overlapping_edges() {
        let raw = "中🙂".repeat(3600);
        let result = super::preview_output(&raw, std::path::Path::new("a.log"));
        assert!(result.len() < raw.len());
        assert!(result.starts_with("full log: a.log\n"));
        assert!(!result.contains('\u{fffd}'));
        assert!(result.matches('中').count() <= 3600);
    }
}

use agent_context::WorkingModel;
use agent_kernel::{Action, Call, Dispatch, Environment, Model, Observation};
use serde_json::{Value, json};
use std::{
    io,
    time::{Duration, Instant},
};

pub struct Proposal<'a> {
    pub id: &'a str,
    pub command: &'a str,
    pub revision: &'a str,
    pub backend: &'a str,
}

pub use agent_protocol::CommandRecord as Record;

pub type Approval<'a> = dyn FnMut(&Proposal<'_>) -> bool + Send + 'a;

pub struct Digital<'a> {
    workspace: &'a mut Workspace,
    backend: &'a Shell,
    files: workspace::Files,
    approve: &'a mut Approval<'a>,
    records: &'a mut Vec<Record>,
    run: String,
    facts: String,
    revision: String,
}

fn valid(command: &str) -> bool {
    !command.trim().is_empty() && !command.contains('\0')
}

fn command(args: &Value) -> Option<(&str, Option<Duration>)> {
    let object = args.as_object()?;
    let text = object.get("command")?.as_str()?;
    if !valid(text) {
        return None;
    }
    let timeout = match object.get("timeout_s") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let seconds = match value {
                Value::Number(number) => number.as_f64()?,
                Value::String(text) => {
                    let text = text.trim();
                    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
                        return None;
                    }
                    text.parse::<f64>().ok()?
                }
                _ => return None,
            };
            if !(1.0..=86_400.0).contains(&seconds) || !seconds.is_finite() {
                return None;
            }
            Some(Duration::from_secs(seconds.trunc() as u64))
        }
    };
    Some((text, timeout))
}

impl<'a> Digital<'a> {
    pub fn new(
        workspace: &'a mut Workspace,
        backend: &'a Shell,
        approve: &'a mut Approval<'a>,
        records: &'a mut Vec<Record>,
    ) -> io::Result<Self> {
        let run = workspace.start_run()?;
        Self::reopen(workspace, backend, approve, records, &run, None)
    }

    pub fn run_id(&self) -> &str {
        &self.run
    }

    /// Present a compact request view while keeping the full transcript and logs.
    pub fn working_model<'m, M: Model<State = Value> + Send>(
        &self,
        model: &'m mut M,
    ) -> impl Model<State = Value, Error = M::Error> + Send + use<'m, M> {
        WorkingModel::new(model)
    }

    pub fn reopen(
        workspace: &'a mut Workspace,
        backend: &'a Shell,
        approve: &'a mut Approval<'a>,
        records: &'a mut Vec<Record>,
        run: &str,
        original: Option<&Workspace>,
    ) -> io::Result<Self> {
        backend.validate_paths(&[workspace.source(), workspace.root(), workspace.outputs()])?;
        if !run.starts_with("run-")
            || !run.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || !workspace.outputs().join(run).symlink_metadata()?.is_dir()
        {
            return Err(io::Error::other("invalid output handle"));
        }
        if original.is_some_and(|base| base.source() != workspace.source()) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if !backend.trusted()
            && workspace.git.is_none()
            && workspace.source().join(".git").symlink_metadata().is_ok()
        {
            workspace.git =
                native::repository(original.unwrap_or(workspace).root())?.map(Into::into);
        }
        let facts = environment::summary(workspace.root(), &backend.tools);
        let (revision, files) = workspace.stamp_snapshot()?;
        Ok(Self {
            workspace,
            backend,
            files,
            approve,
            records,
            run: run.into(),
            facts,
            revision,
        })
    }

    pub fn records(&self) -> &[Record] {
        self.records
    }

    pub fn version(&self) -> io::Result<String> {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(serde_json::to_vec(&(
            &self.run,
            self.backend.id(),
            self.workspace.revision()?,
            workspace::digest_except(&self.workspace.outputs().join(&self.run), &[])?,
            self.records(),
        ))?);
        Ok(format!("{digest:x}"))
    }

    async fn run_command(&mut self, call: &Call) -> io::Result<Observation> {
        let (command, timeout) = command(&call.arguments).ok_or(io::ErrorKind::InvalidInput)?;
        let before = self.revision.clone();
        let approved = (self.approve)(&Proposal {
            id: &call.id,
            command,
            revision: &before,
            backend: self.backend.id(),
        });
        let mut record = Record {
            id: call.id.clone(),
            command: command.into(),
            approved,
            rolled_back: false,
            after: before.clone(),
            before,
            status: "denied".into(),
            output_ref: String::new(),
            elapsed_ms: 0,
        };
        let output = if approved {
            tokio::task::yield_now().await;
            let number = self.records.len() + 1;
            let label = format!("{}/{number}", self.run);
            let started = Instant::now();
            let result = native::execute(
                self.backend,
                self.workspace,
                &record.command,
                &label,
                timeout.unwrap_or(self.backend.timeout),
            )
            .await;
            record.elapsed_ms = started.elapsed().as_millis() as u64;
            match result {
                Ok(outcome) => {
                    record.status = outcome.status.clone();
                    record.output_ref = format!("outputs/{label}");
                    let (revision, files) = self.workspace.stamp_snapshot()?;
                    let mut changes = String::new();
                    record.after = revision;
                    if record.before != record.after {
                        changes = self.files.changes(&files);
                    }
                    self.files = files;
                    self.revision = record.after.clone();
                    self.feedback(&record, outcome, changes, number)
                }
                Err(error) => {
                    record.status = "unconfirmed".into();
                    record.after.clear();
                    self.records.push(record);
                    return Err(error);
                }
            }
        } else {
            "Not executed: denied".into()
        };
        self.records.push(record);
        Ok(Observation {
            id: call.id.clone(),
            output,
        })
    }

    fn feedback(
        &self,
        record: &Record,
        outcome: shell::Outcome,
        mut changes: String,
        number: usize,
    ) -> String {
        if record.status == "exit 127" || outcome.stderr.contains(": command not found") {
            changes.push_str(&format!("\nOn PATH: {}", self.backend.tools.join(" ")));
        }
        if record.before == record.after && !outcome.stderr.is_empty() && record.status == "exit 0"
        {
            // The last command can succeed after an earlier edit failed. Only
            // the revision tells us whether any workspace changes persisted.
            changes.push_str("\nWorkspace unchanged");
        }
        format!(
            "{} $JEEVES_OUTPUTS/{number}/{{stdout,stderr}}{changes}{}{}",
            record.status, outcome.stdout, outcome.stderr
        )
    }
}

impl Environment for Digital<'_> {
    fn action(&self) -> Option<Action> {
        let mut action = Action {
            name: "run_command".into(),
            description: format!(
                "Run a bash command in the working directory. Returns stdout and stderr previews and the exit code; the process group is killed after timeout_s seconds (default 120). {} No stdin. Per-command scratch: $TMPDIR. Full logs: $JEEVES_OUTPUTS. On PATH: {}.{}",
                if self.backend.trusted() {
                    "Host permissions."
                } else {
                    "Sandboxed, no network."
                },
                self.backend.tools.join(" "),
                self.facts,
            ),
            parameters: json!({
                "type": "object",
                "properties": {
                    "command":{"type":"string","minLength":1},
                    "timeout_s":{"type":"integer","minimum":1,"maximum":86400,"description":"seconds before the command is killed"}
                },
                "required": ["command"], "additionalProperties": false
            }),
        };
        if self.backend.tools.contains(&"apply_patch") {
            action.description.push_str(
                " apply_patch applies a unified diff or *** Begin Patch text from stdin or a file.",
            );
        }
        if self.workspace.git.is_some() && self.backend.tools.contains(&"git") {
            action
                .description
                .push_str(" git apply edits files. git diff HEAD compares with the initial copy.");
        }

        Some(action)
    }

    fn accepts(&self, args: &Value) -> bool {
        command(args).is_some()
    }

    fn argument_error(&self, _previous: &[Call]) -> Option<&'static str> {
        Some(
            "Not executed: expected a nonempty command string without NUL and an optional timeout_s between 1 and 86400 seconds.",
        )
    }

    async fn dispatch(&mut self, calls: &[Call]) -> Dispatch {
        if calls
            .iter()
            .any(|c| c.name != "run_command" || !self.accepts(&c.arguments))
        {
            return Dispatch::Cancelled;
        }
        let mut results = Vec::with_capacity(calls.len());
        for call in calls {
            match self.run_command(call).await {
                Ok(receipt) => results.push(receipt),
                Err(_) => return Dispatch::Pending,
            }
        }
        Dispatch::Complete(results)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foreground_commands_only() {
        assert_eq!(
            command(&json!({"command":"ls"})).map(|(c, _)| c),
            Some("ls")
        );
        assert_eq!(
            command(&json!({"command":"ls","timeout_s":10}))
                .map(|(c, t)| (c, t.unwrap().as_secs())),
            Some(("ls", 10))
        );
        for accepted in [
            json!({"command":"ls","timeout_s":null}),
            json!({"command":"ls","timeout_s":10.0}),
            json!({"command":"ls","timeout_s":1.9}),
            json!({"command":"ls","timeout_s":"5"}),
        ] {
            assert!(command(&accepted).is_some(), "{accepted}");
        }
        for bad_timeout in [
            json!({"command":"ls","timeout_s":0}),
            json!({"command":"ls","timeout_s":0.5}),
            json!({"command":"ls","timeout_s":-1}),
            json!({"command":"ls","timeout_s":86401}),
            json!({"command":"ls","timeout_s":"abc"}),
        ] {
            assert!(command(&bad_timeout).is_none(), "{bad_timeout}");
        }
        for extra in [
            json!({"command":"ls","description":"List files"}),
            json!({"command":"ls","mode":"read"}),
            json!({"command":"ls","stdin":"x"}),
            json!({"command":"ls","background":true}),
        ] {
            assert_eq!(command(&extra).map(|(c, _)| c), Some("ls"));
        }
        for bad in [
            json!({"command":"   "}),
            json!({"command":"a\0b"}),
            json!({"command":42}),
            json!({}),
            json!(null),
        ] {
            assert!(command(&bad).is_none());
        }
    }
}
