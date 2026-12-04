//! One entry point per event, each building its payload from a [`Scope`].

use std::path::Path;

use serde_json::{Value, json};

use crate::config::Event;
use crate::outcome::Outcome;
use crate::run::Hooks;

impl Hooks {
    pub async fn pre_tool_use(&self, scope: &Scope<'_>, tool: &str, input: &Value) -> Outcome {
        self.fire(Event::PreToolUse, tool, scope.cwd, scope.tool(tool, input))
            .await
    }

    /// `result` is the handler's text: `Ok` for a result, `Err` for a failure.
    pub async fn post_tool_use(
        &self,
        scope: &Scope<'_>,
        tool: &str,
        input: &Value,
        result: Result<&str, &str>,
    ) -> Outcome {
        let mut payload = scope.tool(tool, input);
        let event = match result {
            Ok(text) => {
                payload["tool_response"] = json!(text);
                Event::PostToolUse
            }
            Err(text) => {
                payload["error"] = json!(text);
                Event::PostToolUseFailure
            }
        };
        self.fire(event, tool, scope.cwd, payload).await
    }

    pub async fn user_prompt_submit(&self, scope: &Scope<'_>, prompt: &str) -> Outcome {
        let mut payload = scope.common();
        payload["prompt"] = json!(prompt);
        self.fire(Event::UserPromptSubmit, "", scope.cwd, payload)
            .await
    }

    /// `Stop` for a turn; `SubagentStop` when `scope.agent_id` names a delegated child loop.
    /// `continued` is true once a Stop hook already sent the model back this turn.
    pub async fn stop(&self, scope: &Scope<'_>, reply: &str, continued: bool) -> Outcome {
        let mut payload = scope.common();
        payload["last_assistant_message"] = json!(reply);
        payload["stop_hook_active"] = json!(continued);
        let event = if scope.agent_id.is_some() {
            Event::SubagentStop
        } else {
            Event::Stop
        };
        self.fire(event, "", scope.cwd, payload).await
    }

    /// Before a delegated child loop starts; `scope` is the parent's, `agent_id` the child's.
    pub async fn subagent_start(&self, scope: &Scope<'_>, agent_id: &str, task: &str) -> Outcome {
        let mut payload = scope.common();
        payload["agent_id"] = json!(agent_id);
        payload["task"] = json!(task);
        self.fire(Event::SubagentStart, "", scope.cwd, payload)
            .await
    }

    /// Whether any handler is configured for `event` right now (re-reads a changed file).
    pub fn wants(&self, event: Event) -> bool {
        let config = self.current();
        !config.disabled && config.groups.contains_key(&event)
    }
}

/// Where an event happened. Built by the caller from its own context, so this crate knows
/// nothing about tool tables or turns.
#[derive(Debug, Clone, Copy, Default)]
pub struct Scope<'a> {
    pub session_id: &'a str,
    /// The turn's working directory (a task's worktree when it has one). Also the
    /// handler's cwd; `None` or a missing directory falls back to the home.
    pub cwd: Option<&'a Path>,
    pub task_run_id: Option<&'a str>,
    /// The tool call's stable id (`tool_use_id`).
    pub invocation_id: Option<&'a str>,
    /// Set inside a delegated child loop: its own session id.
    pub agent_id: Option<&'a str>,
}

impl Scope<'_> {
    fn common(&self) -> Value {
        let mut payload = json!({
            "session_id": self.session_id,
            "cwd": self.cwd.map(|dir| dir.display().to_string()),
        });
        if let Some(run) = self.task_run_id {
            payload["task_run_id"] = json!(run);
        }
        if let Some(agent) = self.agent_id {
            payload["agent_id"] = json!(agent);
        }
        payload
    }

    fn tool(&self, tool: &str, input: &Value) -> Value {
        let mut payload = self.common();
        payload["tool_name"] = json!(tool);
        payload["tool_input"] = input.clone();
        payload["tool_use_id"] = json!(self.invocation_id);
        payload
    }
}
