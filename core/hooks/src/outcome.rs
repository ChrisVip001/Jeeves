//! What the matching handlers answered, merged into one decision.

use serde_json::Value;

use crate::config::{CONTEXT_CAP, Event, Handler};

/// What the matching hooks decided, merged in file order.
#[derive(Debug, Default)]
pub struct Outcome {
    blocks: Vec<String>,
    /// `PreToolUse` only: the first rewritten input.
    pub input: Option<Value>,
    contexts: Vec<String>,
}

impl Outcome {
    /// The block reasons, joined. `None` = nothing blocked.
    pub fn blocked(&self) -> Option<String> {
        (!self.blocks.is_empty()).then(|| self.blocks.join("; "))
    }

    /// Added context, joined and capped at [`CONTEXT_CAP`] characters.
    pub fn context(&self) -> Option<String> {
        if self.contexts.is_empty() {
            return None;
        }
        let joined = self.contexts.join("\n");
        if joined.chars().count() <= CONTEXT_CAP {
            return Some(joined);
        }
        let mut cut: String = joined.chars().take(CONTEXT_CAP).collect();
        cut.push_str("\n(hook context truncated)");
        Some(cut)
    }

    fn block(&mut self, event: Event, label: &str, reason: String) {
        if event.can_block() {
            self.blocks.push(reason);
        } else {
            eprintln!(
                "(jeeves) hook {label} tried to block {}, which cannot be blocked; ignored",
                event.name()
            );
        }
    }

    pub(crate) fn absorb(&mut self, event: Event, handler: &Handler, reply: Reply) {
        let label = handler.label();
        match reply {
            Reply::Failed(why) => self.failure(event, handler, why),
            Reply::Answered {
                code: 2,
                stdout,
                stderr,
            } => {
                let value = json_object(&stdout);
                let reason = value
                    .as_ref()
                    .and_then(|value| value["reason"].as_str())
                    .map(str::to_owned)
                    .or_else(|| (!stderr.trim().is_empty()).then(|| stderr.trim().to_owned()))
                    .unwrap_or_else(|| format!("hook {label} exited with code 2"));
                self.block(event, label, reason);
                if let Some(value) = value {
                    self.read(event, label, &value);
                }
            }
            Reply::Answered {
                code: 0, stdout, ..
            } => match json_object(&stdout) {
                Some(value) => self.read(event, label, &value),
                None if stdout.trim().is_empty() => {}
                None if event.plain_text_is_context() => {
                    self.contexts.push(stdout.trim().to_owned());
                }
                None => {}
            },
            Reply::Answered { code, stderr, .. } => {
                let detail = stderr.trim();
                self.failure(
                    event,
                    handler,
                    if detail.is_empty() {
                        format!("exit code {code}")
                    } else {
                        format!("exit code {code}: {detail}")
                    },
                )
            }
        }
    }

    fn failure(&mut self, event: Event, handler: &Handler, why: String) {
        let line = format!("hook {} failed on {}: {why}", handler.label(), event.name());
        if handler.block_on_failure {
            eprintln!("(jeeves) {line}; its onFailure is block");
            self.blocks.push(line);
        } else {
            eprintln!("(jeeves) {line}; the action proceeds");
        }
    }

    fn read(&mut self, event: Event, label: &str, value: &Value) {
        if let Some(message) = value["systemMessage"].as_str() {
            eprintln!("(jeeves) hook {label}: {message}");
        }
        let specific = &value["hookSpecificOutput"];
        if value["decision"].as_str() == Some("block") {
            let reason = value["reason"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| format!("hook {label} blocked {}", event.name()));
            self.block(event, label, reason);
        }
        match specific["permissionDecision"].as_str() {
            Some("deny") => {
                let reason = specific["permissionDecisionReason"]
                    .as_str()
                    .or(value["reason"].as_str())
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("hook {label} denied this call"));
                self.block(event, label, reason);
            }
            Some(other) => eprintln!(
                "(jeeves) hook {label} answered permissionDecision {other:?}; hooks can only deny, so the session's own permission check decides"
            ),
            None => {}
        }
        if let Some(context) = specific["additionalContext"].as_str()
            && !context.trim().is_empty()
        {
            self.contexts.push(context.trim().to_owned());
        }
        if let Some(input) = specific
            .get("updatedInput")
            .filter(|input| input.is_object())
        {
            if event != Event::PreToolUse {
                eprintln!(
                    "(jeeves) hook {label} returned updatedInput on {}; only PreToolUse can rewrite input",
                    event.name()
                );
            } else if self.input.is_some() {
                eprintln!(
                    "(jeeves) hook {label} also rewrote the input; the first rewrite in hooks.json order wins"
                );
            } else {
                self.input = Some(input.clone());
            }
        }
    }
}

fn json_object(text: &str) -> Option<Value> {
    serde_json::from_str::<Value>(text.trim())
        .ok()
        .filter(Value::is_object)
}

pub(crate) enum Reply {
    Answered {
        code: i32,
        stdout: String,
        stderr: String,
    },
    Failed(String),
}
