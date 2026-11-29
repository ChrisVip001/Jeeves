//! `Acceptance::CommandSucceeds` on an Engine host: runs through the same exec gate and
//! sandbox as `run_command`. Exec off, no sandbox, a refusal by the allow table or an unknown
//! outcome all come back as `Skipped`, never as a pass. Output is kept in the task workspace.

use crate::verification::verify::{CommandFut, CommandOutcome, CommandRunner};
use jeeves_infra::tools::{ToolCtx, ToolRegistry, exec::ExecPolicy};
use std::{path::PathBuf, sync::Arc};

pub struct ExecRunner {
    pub registry: Arc<ToolRegistry>,
    pub ctx: ToolCtx,
    pub policy: Option<ExecPolicy>,
    /// Where the output of each check is written; `None` = not kept.
    pub log_dir: Option<PathBuf>,
}

/// POSIX single-quote one word.
fn quote(word: &str) -> String {
    if !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-./=:,+@%".contains(c))
    {
        return word.to_string();
    }
    format!("'{}'", word.replace('\'', "'\\''"))
}

pub fn shell_line(argv: &[String]) -> String {
    argv.iter().map(|w| quote(w)).collect::<Vec<_>>().join(" ")
}

impl CommandRunner for ExecRunner {
    fn run(&self, argv: Vec<String>, cwd: PathBuf) -> CommandFut {
        let policy = self.policy.clone();
        let registry = self.registry.clone();
        let mut ctx = self.ctx.clone();
        let log_dir = self.log_dir.clone();
        Box::pin(async move {
            let Some(policy) = policy else {
                return CommandOutcome::Skipped("exec off".into());
            };

            let command = format!(
                "cd {} && {}",
                quote(&cwd.display().to_string()),
                shell_line(&argv)
            );
            ctx.worktree = policy.worktree.clone();
            if let Err(reason) = registry
                .admit_call(
                    &mut ctx,
                    "run_command",
                    &serde_json::json!({ "command": command }),
                )
                .await
            {
                return CommandOutcome::Skipped(reason);
            }
            let (code, text) = match jeeves_infra::tools::exec::execute_process(
                &command,
                &policy,
                &[cwd],
                ctx.approval.as_deref(),
                None,
                ctx.on_uncertain,
            )
            .await
            {
                Ok(measured) => measured,
                Err(reason) => return CommandOutcome::Skipped(reason.to_string()),
            };
            let outcome = CommandOutcome::Ran {
                code,
                output: text.clone(),
            };
            if let (Some(dir), CommandOutcome::Ran { .. }) = (log_dir, &outcome) {
                let name = format!("check-{:016x}.log", fnv(&argv.join("\0")));
                if let Some(root) = &policy.worktree
                    && let Err(error) =
                        jeeves_infra::tools::roots::check_worktree(root, &dir.join(&name))
                {
                    eprintln!("(jeeves) check output was not kept: {error}");
                    return outcome;
                }
                if std::fs::create_dir_all(&dir).is_ok()
                    && let Err(e) = std::fs::write(dir.join(&name), &text)
                {
                    eprintln!("(jeeves) check output was not kept ({name}): {e}");
                }
            }
            outcome
        })
    }
}

fn fnv(text: &str) -> u64 {
    text.bytes().fold(0xcbf29ce484222325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argv_is_quoted_never_interpreted() {
        let line = shell_line(&[
            "echo".into(),
            "a b".into(),
            "x;rm -rf /".into(),
            "it's".into(),
        ]);
        assert_eq!(line, "echo 'a b' 'x;rm -rf /' 'it'\\''s'");
    }
}
