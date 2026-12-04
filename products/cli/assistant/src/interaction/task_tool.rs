//! The `task` tool: how the main conversation hands work to a task thread.
//!
//! There is no separate router model any more. The main conversation is one ordinary turn; when
//! a goal needs a durable thread, that turn calls this tool. Work that can finish inside the
//! conversation does not come here. The tool exists only for the human interaction that owns it,
//! and it cannot invent work: every instruction must be a verbatim span of the human's current message.
use crate::delegation::{available_spans, task_input};
use crate::host::{AssistantHost, EventOutlet};
use jeeves_protocol::{AcceptanceView, InteractionStartParams, TaskActionParams, TaskCreateParams};
use jeeves_tools::Tool;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

pub const NAME: &str = "task";
const MAX_ITEMS: usize = 4;

const DESCRIPTION: &str = "Open a durable task thread only for work that must persist: it survives restarts, needs its own working directory, or is measured by checks kept on record. Conversation, advice, progress questions and work that needs a few tools, sources or an approval are handled in the conversation instead. \
create: one item per independent persistent goal (at most 4), each with a short outcome title and `instruction` copied word for word from the human's current message. acceptance: objectively checkable deliverables, using paths, literal text and commands the human named. goal_draft: one sentence in the human's language saying what must be true when acceptance cannot express it; it takes effect only after the person confirms. after_task_ids: only when the human asks to wait for existing tasks (resolve them with list); report it as waiting, not started. \
continue: pass a follow-up to an existing task_id once; add acceptance for any newly named file, text or command, since earlier checks do not carry over. Ask if the target task is unclear. \
cancel: stop a task the human asked to stop. list: the 20 newest tasks in this conversation.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    title: String,
    instruction: String,
    #[serde(rename = "documentInputs", default)]
    document_inputs: Option<crate::task_document::Sources>,
    #[serde(default)]
    acceptance: Vec<AcceptanceView>,
    #[serde(default)]
    after_task_ids: Vec<String>,
    /// A "done when" sentence for the person to confirm. Inert until they do.
    #[serde(default)]
    goal_draft: Option<String>,
}

impl Item {
    fn acceptance(&self) -> Result<Vec<AcceptanceView>, String> {
        quoted_checks(&self.instruction, &self.acceptance)
    }
}

/// Checks are only as good as their source: every path, literal and command must appear in the
/// human's own instruction, so the model cannot invent a target that happens to pass.
fn quoted_checks(
    instruction: &str,
    checks: &[AcceptanceView],
) -> Result<Vec<AcceptanceView>, String> {
    for check in checks {
        jeeves_verify::verify::Acceptance::from_view(check)?;
        for literal in [&check.path, &check.pattern, &check.cwd]
            .into_iter()
            .flatten()
        {
            if !instruction.contains(literal) {
                return Err(
                    "Acceptance paths and literal text must come from the human instruction".into(),
                );
            }
        }
        if let Some(argv) = &check.argv
            && !instruction.contains(&argv.join(" "))
        {
            return Err("An acceptance command must be named in the human instruction".into());
        }
    }
    Ok(checks.to_vec())
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Call {
    Create {
        items: Vec<Item>,
    },
    Continue {
        task_id: String,
        instruction: Option<String>,
        #[serde(default)]
        acceptance: Vec<AcceptanceView>,
    },
    Cancel {
        task_id: String,
    },
    List,
}

/// The shared shape of `items[].acceptance` and a follow-up's `acceptance`. The kinds come from
/// the verifier, so the model is never offered a condition nothing can check.
fn acceptance_schema() -> Value {
    json!({
        "type":"array", "items":{"type":"object","required":["kind"],"additionalProperties":false,
            "properties":{
                "kind":{"type":"string","enum":jeeves_verify::verify::model_kinds()},
                "path":{"type":"string"},"pattern":{"type":"string"},"min":{"type":"integer"},
                "pointer":{"type":"string"},"expectedJson":{"type":"string"},
                "argv":{"type":"array","items":{"type":"string"}},"cwd":{"type":"string"},
                "tool":{"type":"string"},"receiptKind":{"type":"string"},"refPrefix":{"type":"string"},"label":{"type":"string"}
            }}
    })
}

/// The shared shape of the `task` tool schema.
fn input_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "action": {"type": "string", "enum": ["create", "continue", "cancel", "list"]},
            "items": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "title": {"type": "string", "description": "Short summary of the requested outcome in the human's language"},
                        "instruction": {"type": "string", "description": "Exact contiguous substring of the human's message"},
                        "documentInputs": {"type":"string","enum":["uploadOnly","additionalContext"],"description":"For a Markdown or JSON deliverable based on an uploaded text file, specify uploadOnly when the uploaded text and copied instruction contain everything needed. For other tasks using an uploaded text file, select additionalContext. For uploadOnly, provide the human-requested file acceptance criteria for the single output."},
                        "acceptance": acceptance_schema(),
                        "after_task_ids": {"type":"array","maxItems":8,"uniqueItems":true,"items":{"type":"string"},"description":"Existing task IDs whose verified delivery the human explicitly asked to wait for"},
                        "goal_draft": {"type": "string", "description": "One sentence naming what must be true for this to count as done; takes effect only after the person confirms it. Omit when acceptance already measures the outcome."}
                    },
                    "required": ["title", "instruction"]
                }
            },
            "task_id": {"type": "string"},
            "acceptance": acceptance_schema(),
            "instruction": {"type": "string", "description": "continue only: exact substring of the human's message; omit to pass the whole message"}
        },
        "required": ["action"]
    })
}

/// Build the tool for one interaction. It captures the message it may quote from.
pub(super) fn build(
    server: Box<dyn AssistantHost>,
    p: InteractionStartParams,
    sink: Box<dyn EventOutlet>,
) -> Tool {
    let spans: Arc<Mutex<Vec<(usize, usize)>>> = Arc::default();
    Tool {
        name: NAME.into(),
        description: DESCRIPTION.into(),
        input_schema: input_schema(),
        handler: Arc::new(move |ctx, args: Value| {
            let (server, p, sink, spans) =
                (server.clone_host(), p.clone(), sink.clone(), spans.clone());
            Box::pin(async move {
                let call: Call = match serde_json::from_value(args) {
                    Ok(call) => call,
                    Err(e) => anyhow::bail!("invalid task call ({e})"),
                };
                run(
                    server.as_ref(),
                    &p,
                    sink.as_ref(),
                    &spans,
                    call,
                    ctx.invocation_id.as_deref(),
                )
                .await
                .map_err(anyhow::Error::msg)
            })
        }),
    }
}

async fn run(
    server: &dyn AssistantHost,
    p: &InteractionStartParams,
    sink: &dyn EventOutlet,
    spans: &Mutex<Vec<(usize, usize)>>,
    call: Call,
    invocation: Option<&str>,
) -> Result<String, String> {
    match call {
        Call::List => {
            let rows = if let Some(source) = &p.source {
                let ids = jeeves_state::interactions::tasks_from_source(
                    server.pool(),
                    &p.session_id,
                    &source.channel,
                    &source.chat_id,
                    &source.sender_id,
                )
                .await
                .map_err(|error| error.to_string())?;
                let mut rows = Vec::new();
                for id in ids {
                    if let Ok(row) = owned_task(server, p, &id).await {
                        rows.push(row);
                    }
                }
                rows
            } else {
                server
                    .tasks()
                    .list_for_session(&p.session_id, 20)
                    .await
                    .map_err(|e| e.to_string())?
            };
            if rows.is_empty() {
                return Ok("No tasks in this conversation yet.".into());
            }
            Ok(rows
                .iter()
                .map(|t| format!("{} · {} · {}", t.id, t.title, t.status.as_str()))
                .collect::<Vec<_>>()
                .join("\n"))
        }
        Call::Create { items } => {
            if items.is_empty() || items.len() > MAX_ITEMS {
                return Err("a message may dispatch 1 to 4 independent tasks".into());
            }
            if items
                .iter()
                .any(|item| item.title.trim().is_empty() || item.title.chars().count() > 120)
            {
                return Err("invalid task title".into());
            }
            let fresh = available_spans(
                &p.message,
                items.iter().map(|item| item.instruction.as_str()),
                &spans.lock().expect("span lock"),
            )?;
            let checks = items
                .iter()
                .map(Item::acceptance)
                .collect::<Result<Vec<_>, _>>()?;
            for item in &items {
                validate_dependencies(server, p, item).await?;
            }
            let context = if p.source.is_none() {
                task_context(server, &p.session_id).await?
            } else {
                String::new()
            };
            let mut lines = Vec::new();
            for ((item, acceptance), span) in items.iter().zip(checks).zip(fresh) {
                lines.push(
                    start_one(
                        server,
                        p,
                        sink,
                        &context,
                        item,
                        acceptance,
                        (invocation, None),
                    )
                    .await?,
                );
                spans.lock().expect("span lock").push(span);
            }
            Ok(lines.join("\n"))
        }
        Call::Continue {
            task_id,
            instruction,
            acceptance,
        } => {
            let text = instruction.as_deref().unwrap_or(&p.message);
            let fresh = available_spans(&p.message, [text], &spans.lock().expect("span lock"))?;
            let acceptance = quoted_checks(text, &acceptance)?;
            let task = continue_task(server, p, &task_id, text, &acceptance, sink, || {
                spans.lock().expect("span lock").extend(fresh);
            })
            .await?;
            Ok(format!("Passed the follow-up to \"{}\".", task.title))
        }
        Call::Cancel { task_id } => {
            let row = owned_task(server, p, &task_id).await?;
            server
                .cancel_task(
                    sink,
                    TaskActionParams {
                        task_id: row.id.clone(),
                        reason: Some("cancelled from the main conversation".into()),
                    },
                )
                .await
                .map_err(|e| e.message)?;
            Ok(format!("Cancelled \"{}\".", row.title))
        }
    }
}

pub(super) async fn start_capability(
    server: &dyn AssistantHost,
    p: &InteractionStartParams,
    sink: &dyn EventOutlet,
    cmd: jeeves_deep_research::capability_pack::TaskCommand,
) -> Result<String, String> {
    let item = Item {
        title: cmd.title.into(),
        document_inputs: None,
        instruction: p.message.clone(),
        acceptance: vec![],
        after_task_ids: vec![],
        goal_draft: None,
    };
    start_one(
        server,
        p,
        sink,
        "",
        &item,
        vec![AcceptanceView {
            kind: cmd.check.into(),
            ..Default::default()
        }],
        (None, Some(cmd.pack)),
    )
    .await
}

async fn start_one(
    server: &dyn AssistantHost,
    p: &InteractionStartParams,
    sink: &dyn EventOutlet,
    context: &str,
    item: &Item,
    acceptance: Vec<AcceptanceView>,
    (invocation, pack): (Option<&str>, Option<&str>),
) -> Result<String, String> {
    let document = crate::task_document::prepare(
        server,
        p,
        item.document_inputs,
        &acceptance,
        item.after_task_ids.is_empty(),
    )
    .await
    .map_err(|e| e.to_string())?;
    let packet = super::handoff::Assignment {
        document,
        request: p,
        invocation,
        instruction: &item.instruction,
        context,
        message: task_input(context, &p.message, &item.instruction),
    };
    let task = server
        .create_task(
            TaskCreateParams {
                capability_pack: pack.map(str::to_owned),
                evidence_reads: None,
                depends_on_task_ids: (!item.after_task_ids.is_empty())
                    .then(|| item.after_task_ids.clone()),
                session_id: Some(p.session_id.clone()),
                title: item.title.clone(),
                goal_condition: None,
                goal_draft: item.goal_draft.clone(),
                max_rounds: None,
                tier: None,
                acceptance,
                budget: None,
                cwd: p.cwd.clone(),
                repo: None,
                parent_task_id: None,
                code_checks: vec![],
            },
            Some(&packet),
        )
        .await
        .map_err(|e| e.message)?
        .task;
    if packet.document.is_some() {
        crate::task_document::kick(server, sink, &task.id);
    } else {
        server.kick_dispatch(sink);
    }
    let mut line = format!("• {} ({}): queued", item.title, task.id);
    if let Some(waiting) = task.waiting_for_task_ids {
        line.push_str(&format!(
            "\nWaiting for verified delivery from: {}",
            waiting.join(", ")
        ));
    }
    Ok(line)
}

async fn validate_dependencies(
    server: &dyn AssistantHost,
    p: &InteractionStartParams,
    item: &Item,
) -> Result<(), String> {
    for id in &item.after_task_ids {
        let row = owned_task(server, p, id).await?;
        if item.instruction.contains(id) {
            continue;
        }
        let matches = jeeves_state::interactions::count_matching_task(
            server.pool(),
            &p.session_id,
            &row.title,
            p.source
                .as_ref()
                .map(|s| (s.channel.as_str(), s.chat_id.as_str(), s.sender_id.as_str())),
        )
        .await
        .map_err(|error| error.to_string())?;
        if !item.instruction.contains(&row.title) || matches != 1 {
            return Err("Each prerequisite must be named unambiguously in the human instruction by ID or exact title".into());
        }
    }
    Ok(())
}

/// The ids of the tasks a `task` call queued, read back from its own `• title (id): queued` lines.
pub(super) async fn owned_task(
    server: &dyn AssistantHost,
    p: &InteractionStartParams,
    task_id: &str,
) -> Result<jeeves_state::TaskRow, String> {
    let task = server
        .tasks()
        .get(task_id)
        .await
        .map_err(|e| e.to_string())?
        .ok_or("task does not exist")?;
    if task.session_id.as_deref() != Some(&p.session_id) {
        return Err("task belongs to another conversation".into());
    }
    if let Some(source) = &p.source {
        let origin = jeeves_state::task_sources::get(server.pool(), task_id)
            .await
            .map_err(|error| error.to_string())?;
        if !origin.is_some_and(|origin| {
            origin.channel == source.channel
                && origin.account_id == source.account_id
                && origin.chat_id == source.chat_id
                && origin.sender_id == source.sender_id
        }) {
            return Err("this task is unavailable in this channel conversation".into());
        }
    }
    Ok(task)
}

pub(super) async fn continue_task(
    server: &dyn AssistantHost,
    p: &InteractionStartParams,
    task_id: &str,
    text: &str,
    acceptance: &[AcceptanceView],
    sink: &dyn EventOutlet,
    on_accepted: impl FnOnce(),
) -> Result<jeeves_state::TaskRow, String> {
    let lock = server.session_write_lock(&format!("task-control:{task_id}"));
    let _guard = lock.lock().await;
    let task = owned_task(server, p, task_id).await?;
    if crate::task_document::owns(server, task_id)
        .await
        .map_err(|e| e.to_string())?
    {
        return Err("This document is bound to its approved source and objective; use the task controls or add a follow-up after delivery".into());
    }
    let has_attachments = p.attachments.as_ref().is_some_and(|a| !a.is_empty());
    let queue = jeeves_state::dispatch::TaskDispatch::new(server.pool().clone());
    if !acceptance.is_empty() && task.status != jeeves_state::TaskStatus::Done {
        return Err("new acceptance checks apply only to a finished task; wait for this run to end, then pass the follow-up with its checks".into());
    }
    match task.status {
        jeeves_state::TaskStatus::Running => {
            if has_attachments {
                return Err(
                    "wait for this task to finish before adding new image attachments".into(),
                );
            }
            let turn = task
                .current_turn_id
                .as_deref()
                .ok_or("Task has no active turn")?;
            let run = server
                .runs()
                .for_turn(turn)
                .await
                .map_err(|e| e.to_string())?
                .ok_or("Task has no active run")?;
            let recorded = jeeves_runtime::revisions::record(
                server.pool(),
                task_id,
                &run.id,
                &p.message_id,
                text,
            )
            .await
            .map_err(|e| e.to_string())?;
            if recorded {
                server.withdraw_superseded_sends(turn);
            }
        }
        jeeves_state::TaskStatus::Pending => {
            if has_attachments {
                return Err("wait for the queued task before adding new images".into());
            }
            if !queue
                .append_pending(task_id, text, &p.message_id)
                .await
                .map_err(|e| e.to_string())?
            {
                return Err("task is starting; retry after its status updates".into());
            }
        }
        jeeves_state::TaskStatus::NeedsAttention
            if p.source.is_none()
                && task.last_stop_reason.as_deref() == Some(jeeves_deep_research::INCOMPLETE) =>
        {
            if has_attachments {
                return Err("Research continuation accepts public-source instructions only".into());
            }
            queue
                .continue_research(
                    task_id,
                    text,
                    &p.message_id,
                    jeeves_deep_research::INCOMPLETE,
                )
                .await
                .map_err(|e| e.to_string())?;
            server.kick_dispatch(sink);
        }
        jeeves_state::TaskStatus::Done => {
            if jeeves_state::research::has_evidence(server.pool(), task_id)
                .await
                .map_err(|e| e.to_string())?
            {
                return Err("Start a new research request to amend an accepted report".into());
            }

            let attachments = serde_json::to_string(&p.attachments.clone().unwrap_or_default())
                .map_err(|e| e.to_string())?;
            let checks =
                crate::workbench::task::normalise_acceptance(acceptance).map_err(|e| e.message)?;
            queue
                .continue_finished(task_id, text, &attachments, &p.message_id, &checks)
                .await
                .map_err(|e| e.to_string())?;
            server.kick_dispatch(sink);
        }
        _ => return Err(
            "this task needs review; use its resume or reconciliation controls before continuing"
                .into(),
        ),
    }
    on_accepted();
    let fresh = server
        .tasks()
        .get(task_id)
        .await
        .map_err(|e| e.to_string())?
        .ok_or("task no longer exists")?;
    crate::workbench::task::notify(sink, &fresh, Some("human follow-up accepted"));
    Ok(fresh)
}

/// A bounded source snapshot lets "implement that plan" retain its human context.
/// Worker transcripts never enter this packet; only the main conversation is read.
async fn task_context(server: &dyn AssistantHost, session: &str) -> Result<String, String> {
    let history = server
        .chat()
        .recent_exchanges(session, 2)
        .await
        .map_err(|e| e.to_string())?;
    let recent: Vec<_> = history
        .into_iter()
        .map(|(user, assistant)| {
            json!({
                "user": user.chars().take(2000).collect::<String>(),
                "assistant": assistant.chars().take(3000).collect::<String>()
            })
        })
        .collect();
    if recent.is_empty() {
        Ok(String::new())
    } else {
        serde_json::to_string(&recent).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follow_up_checks_must_quote_the_follow_up() {
        let check = |path: &str| -> AcceptanceView {
            serde_json::from_value(json!({"kind":"fileContains","path":path,"pattern":"已复核"}))
                .unwrap()
        };
        let follow_up = "在 review.md 末尾补一句「已复核」";
        assert!(quoted_checks(follow_up, &[check("review.md")]).is_ok());
        assert!(quoted_checks(follow_up, &[check("other.md")]).is_err());
        assert!(quoted_checks("再用一句话总结。", &[check("review.md")]).is_err());
    }

    #[test]
    fn task_tool_schema_exposes_only_generic_task_actions() {
        let schema = input_schema();
        let actions = schema["properties"]["action"]["enum"].as_array().unwrap();
        assert_eq!(actions, &["create", "continue", "cancel", "list"]);
        assert!(!DESCRIPTION.contains("draft_email"));
    }

    #[test]
    fn the_acceptance_kinds_offered_come_from_the_verifier() {
        let schema = input_schema();
        let kinds = schema["properties"]["acceptance"]["items"]["properties"]["kind"]["enum"]
            .as_array()
            .unwrap();
        assert_eq!(kinds, &jeeves_verify::verify::model_kinds());
        for kind in jeeves_verify::verify::HOST_SUPPLIED {
            assert!(
                !kinds.iter().any(|offered| offered == kind),
                "{kind} is satisfiable only by the host"
            );
        }
    }
}
