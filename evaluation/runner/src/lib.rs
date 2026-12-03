//! `jeeves-eval-runner` — evaluation, the diamond before release.
//!
//! Deterministic evals run the same `run_turn` in-process with a scripted model —
//! offline, 0/1, reproducible, the same infrastructure as unit tests; judge uses real
//! models; the release gate is guarded by the deterministic evals' exit code.
//!
//! Three tiers, cheap to expensive:
//!
//!   * deterministic: scripted model + assertions (what the reply contains, which tools, how many turns). Offline, deterministic, must pass 100% — they are the release gate.
//!   * judge: a real model answers one turn; a referee small model scores 0-10 by rubric. Needs a key; scores don't block release.
//!   * arena: dual-model racing is **not done** — more show than engineering value, see README.
//!
//! Reports land in `<home>/eval_report.json`, history appends to `<home>/eval_runs.jsonl`
//! — the same "ledger on disk" rule as trace/usage.

pub mod jsonl;
pub mod judge;
pub mod replay;
pub mod report;
pub mod research;

pub use research::run_research;
pub mod scenario;

use std::path::{Path, PathBuf};

/// `{{home}}` in cases always expands to a **forward-slash** path.
///
/// Fixture files often embed it inside JSON (mcp.json args, tool arguments), while a
/// Windows home looks like `C:\Users\…\Temp\.tmp42`: backslashes are illegal JSON
/// escapes, so the fixture would be judged "not valid JSON" and the case fails on its
/// own fixture. Forward slashes are legal separators in the Windows file API — both read.
fn expand_home(text: &str, home: &Path) -> String {
    text.replace("{{home}}", &home.display().to_string().replace('\\', "/"))
}
use std::sync::{Arc, Mutex};

use anyhow::Result;
use jeeves_app_server::{
    EventSink, Frame, MAIN_SESSION, Server, handle, open as open_server, run_turn,
};
use jeeves_protocol::{JsonRpcRequest, RequestId, ServerNotification, TurnStartParams};
use jeeves_provider::{CreateRequest, CreateResponse, Resolved};

use scenario::{Expectations, Scenario};

/// The referee for `jeeves judge` and the research benchmark: `JEEVES_JUDGE_MODEL`, else the small
/// model, so the model under test never grades itself by default.
pub(crate) fn judge_model(resolved: &Resolved) -> String {
    std::env::var("JEEVES_JUDGE_MODEL").unwrap_or_else(|_| resolved.small_model.clone())
}

/// The harvest after one case runs (shared by deterministic and judge).
#[derive(Debug, Default)]
pub struct TurnOutput {
    pub reply: String,
    pub tools: Vec<String>,
    pub iterations: i32,
    pub interrupted: bool,
    pub consolidation_new_facts: i32,
    /// How many approval questions the case's turns asked in total (accumulated like `tools`).
    pub approvals: usize,
    /// Raw output of each tool execution — for asserting "the tool really succeeded".
    pub tool_outputs: Vec<String>,
    /// The wire events this run produced, in order (accumulated across turns).
    ///
    /// Two shapes are recorded on purpose: the plain name (`toolStarted`) and the qualified one
    /// (`toolStarted:run_command`, `toolCompleted:run_command:error`). A case can then say "some
    /// tool started" or "this tool failed" without a second assertion channel.
    pub events: Vec<String>,
    /// Full text of each model request, in order — raw material for prompt assertions.
    pub prompts: Vec<String>,
    /// The task's final status, when the case created one (0.14).
    pub task_status: Option<String>,
    /// Whether every acceptance condition passed (only set when there were conditions).
    pub task_checks_passed: Option<bool>,
    /// How many deliverables the task recorded.
    pub task_artifacts: usize,
}

/// The verdict on one assertion: empty on pass, "why" on failure.
type Verdict = Vec<String>;

fn check_contains(where_: &str, text: &str, needles: &[String], fails: &mut Verdict) {
    for needle in needles {
        if !text.contains(needle.as_str()) {
            fails.push(format!(
                "{where_} should contain {needle:?}, actually: {text:?}"
            ));
        }
    }
}

fn check_not_contains(where_: &str, text: &str, banned: &[String], fails: &mut Verdict) {
    for needle in banned {
        if text.contains(needle.as_str()) {
            fails.push(format!(
                "{where_} should not contain {needle:?}, actually: {text:?}"
            ));
        }
    }
}

fn score(expect: &Expectations, out: &TurnOutput) -> Verdict {
    let mut fails = Verdict::new();
    check_contains("reply", &out.reply, &expect.reply_contains, &mut fails);
    check_not_contains("reply", &out.reply, &expect.reply_not_contains, &mut fails);
    if !expect.tools_used.is_empty() && out.tools != expect.tools_used {
        fails.push(format!(
            "tool sequence should be {:#?}, actually {:#?}",
            expect.tools_used, out.tools
        ));
    }
    for needle in &expect.tool_output_contains {
        if !out.tool_outputs.iter().any(|o| o.contains(needle.as_str())) {
            fails.push(format!(
                "no tool output contains {needle:?} (actual outputs {:#?})",
                out.tool_outputs
            ));
        }
    }
    if let Some(iterations) = expect.iterations
        && out.iterations != iterations
    {
        fails.push(format!(
            "expected {iterations} rounds, actually {}",
            out.iterations
        ));
    }
    if let Some(want) = expect.consolidation_new_facts
        && out.consolidation_new_facts != want
    {
        fails.push(format!(
            "consolidation should distil {want}, actually {}",
            out.consolidation_new_facts
        ));
    }
    if let Some(want) = expect.approvals
        && out.approvals != want
    {
        fails.push(format!(
            "approval should be asked {want} times, actually {}",
            out.approvals
        ));
    }
    if !expect.events.is_empty() {
        let mut cursor = 0usize;
        for (index, want) in expect.events.iter().enumerate() {
            let found = out.events[cursor..]
                .iter()
                .position(|actual| actual == want || actual.starts_with(&format!("{want}:")));
            match found {
                Some(offset) => cursor += offset + 1,
                None => {
                    fails.push(format!(
                        "event {} should be {want:?}, but it does not appear after {cursor}; actual: {}",
                        index + 1,
                        if out.events.is_empty() {
                            "(not a single event)".to_string()
                        } else {
                            out.events.join(" → ")
                        }
                    ));
                    break;
                }
            }
        }
    }
    if let Some(want) = expect.interrupted
        && out.interrupted != want
    {
        fails.push(format!(
            "interrupted should be {want}, actually {}",
            out.interrupted
        ));
    }
    if let Some(want) = &expect.task_status
        && out.task_status.as_deref() != Some(want.as_str())
    {
        fails.push(format!(
            "task status should be {want:?}, actually {:?}",
            out.task_status
        ));
    }
    if let Some(want) = expect.task_checks_passed
        && out.task_checks_passed != Some(want)
    {
        fails.push(format!(
            "acceptance should be passed={want}, actually {:?}",
            out.task_checks_passed
        ));
    }
    if let Some(want) = expect.task_artifacts
        && out.task_artifacts != want
    {
        fails.push(format!(
            "expected {want} deliverables, actually {}",
            out.task_artifacts
        ));
    }
    let all = out.prompts.join("\n---\n");
    check_contains("model request", &all, &expect.prompt_contains, &mut fails);
    check_not_contains(
        "model request",
        &all,
        &expect.prompt_not_contains,
        &mut fails,
    );
    match out.prompts.last() {
        Some(last) => {
            check_contains(
                "the last request",
                last,
                &expect.last_prompt_contains,
                &mut fails,
            );
            check_not_contains(
                "the last request",
                last,
                &expect.last_prompt_not_contains,
                &mut fails,
            );
        }
        None if !expect.last_prompt_contains.is_empty() => {
            fails.push("there is no model request to assert on".to_string());
        }
        None => {}
    }
    fails
}

/// A provider wrapper: carbon-copies each request's full text — raw material for
/// prompt assertions. `inner` is the scripted mock; zero changes beyond the copy.
struct RecordingProvider {
    inner: Arc<dyn jeeves_provider::Provider>,
    prompts: Mutex<Vec<String>>,
}

fn render(request: &CreateRequest) -> String {
    let mut text = request.system_text().unwrap_or_default();
    for tool in &request.tools {
        text.push_str(&format!("\n[tool {} {}]", tool.name, tool.description));
    }
    for message in &request.messages {
        text.push('\n');
        for block in &message.content {
            match block {
                jeeves_provider::ContentBlock::Text { text: t } => text.push_str(t),
                jeeves_provider::ContentBlock::ToolUse { name, input, .. } => {
                    text.push_str(&format!("[tool_use {name} {input}]"));
                }
                jeeves_provider::ContentBlock::ToolResult { content, .. } => {
                    text.push_str(&format!("[tool_result {content}]"));
                }
                jeeves_provider::ContentBlock::Image { media_type, data } => {
                    text.push_str(&format!("[image {media_type} {}b]", data.len()));
                }
                jeeves_provider::ContentBlock::ResponseItem { .. }
                | jeeves_provider::ContentBlock::ContinuationRoute { .. } => {}
                jeeves_provider::ContentBlock::OpenAiReasoning { .. }
                | jeeves_provider::ContentBlock::Thinking { .. }
                | jeeves_provider::ContentBlock::RedactedThinking { .. } => {}
            }
        }
    }
    text
}

type ProviderFuture<'a> = std::pin::Pin<
    Box<
        dyn std::future::Future<Output = Result<CreateResponse, jeeves_provider::ProviderError>>
            + Send
            + 'a,
    >,
>;

impl jeeves_provider::Provider for RecordingProvider {
    fn create(&self, request: CreateRequest) -> ProviderFuture<'_> {
        self.prompts.lock().expect("lock").push(render(&request));
        self.inner.create(request)
    }

    fn stream(
        &self,
        request: CreateRequest,
        on_text: jeeves_provider::TextSink,
    ) -> ProviderFuture<'_> {
        self.prompts.lock().expect("lock").push(render(&request));
        self.inner.stream(request, on_text)
    }
}

/// Starts a clean home + server, installs the scripted model, and runs every turn of
/// the case.
///
/// Each case gets a brand-new state.db: consolidation counts, history, and facts stay
/// separate — no ordering between evals, so a failure has exactly one cause.
async fn run_scenario(home: &Path, scenario: &Scenario) -> Result<TurnOutput> {
    let settings = jeeves_config::Settings {
        home: home.to_path_buf(),
        api_key: Some("eval-dummy".to_string()),
        history_turns: scenario.settings.history_turns.unwrap_or(12),
        consolidate_every: scenario.settings.consolidate_every.unwrap_or(6),
        retrieval_top_k: scenario.settings.retrieval_top_k.unwrap_or(4),
        max_tokens: scenario
            .settings
            .max_tokens
            .unwrap_or(jeeves_config::Settings::default().max_tokens),
        turn_token_budget: scenario.settings.turn_token_budget.unwrap_or(0),
        context_window: scenario.settings.context_window,
        compact_threshold: scenario.settings.compact_threshold.unwrap_or(0.8),
        exec_enabled: scenario.settings.exec_enabled.unwrap_or(false),
        write_enabled: scenario.settings.write_enabled.unwrap_or(false),
        delegate_enabled: scenario.settings.delegate_enabled.unwrap_or(false),
        plan_enabled: scenario.settings.plan_enabled.unwrap_or(false),
        exec_allow: scenario.settings.exec_allow.clone().unwrap_or_default(),
        approval: scenario
            .settings
            .approval
            .clone()
            .unwrap_or_else(|| "never".to_string()),
        approval_timeout_secs: scenario.settings.approval_timeout_secs.unwrap_or(120),
        tool_result_total_chars: scenario.settings.tool_result_total_chars.unwrap_or(200_000),
        tool_result_max_chars: scenario.settings.tool_result_max_chars.unwrap_or(30_000),
        tool_result_keep_recent: scenario.settings.tool_result_keep_recent.unwrap_or(3),
        soul_mode: scenario
            .settings
            .soul_mode
            .clone()
            .unwrap_or_else(|| "auto".to_string()),
        tool_policy: scenario
            .settings
            .tool_policy
            .clone()
            .unwrap_or_else(|| jeeves_config::Settings::default().tool_policy),
        skill_index_tokens: scenario.settings.skill_index_tokens.unwrap_or(200),
        skill_body_tokens: scenario.settings.skill_body_tokens.unwrap_or(1_200),
        context_warn_ratio: scenario.settings.context_warn_ratio.unwrap_or(85),
        ..jeeves_config::Settings::default()
    };
    settings.ensure_home()?;
    for (relative, content) in scenario.files.iter().flatten() {
        let relative = Path::new(relative);
        if !relative.components().all(|c| {
            matches!(
                c,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        }) {
            anyhow::bail!(
                "a case file path must be relative to its home: {}",
                relative.display()
            );
        }
        let path = home.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, expand_home(content, home))?;
    }

    let mut server = open_server(&settings).await?;
    let recording = Arc::new(RecordingProvider {
        inner: Arc::new(scenario.build_mock(home)),
        prompts: Mutex::new(Vec::new()),
    });
    server.install_provider(Resolved {
        provider_id: "eval-mock".to_string(),
        client: recording.clone(),
        model: "eval-model".to_string(),
        small_model: "eval-small".to_string(),
        context_window: jeeves_provider::DEFAULT_CONTEXT_WINDOW,
        vision: false,
    });

    let mut task_id: Option<String> = None;
    if let Some(spec) = &scenario.task {
        let id = create_case_task(&server, spec, scenario, home).await?;
        let receipts = jeeves_state::Receipts::new(server.state_pool());
        for seeded in &spec.receipts {
            let row = receipts
                .claim(&id, None, &seeded.kind, &seeded.reference)
                .await?;
            match seeded.status.as_str() {
                "claimed" => {}
                "confirmed" => receipts.confirm(row, None).await?,
                "failed" => receipts.fail(row, None).await?,
                other => anyhow::bail!("unknown receipt status in a case: {other}"),
            }
        }
        task_id = Some(id);
    }

    let mut output = TurnOutput::default();
    for (turn_index, turn) in scenario.effective_turns().into_iter().enumerate() {
        if turn.restart {
            drop(server);
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
            server = loop {
                match open_server(&settings).await {
                    Ok(server) => break server,
                    Err(error)
                        if error.to_string().contains(
                            "A Jeeves runtime for this state database is already running",
                        ) && tokio::time::Instant::now() < deadline =>
                    {
                        eprintln!(
                            "(jeeves) eval restart waiting for the previous runtime to release ownership"
                        );
                        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                    }
                    Err(error) => return Err(error),
                }
            };
            server.install_provider(Resolved {
                provider_id: "eval-mock".to_string(),
                client: recording.clone(),
                model: "eval-model".to_string(),
                small_model: "eval-small".to_string(),
                context_window: jeeves_provider::DEFAULT_CONTEXT_WINDOW,
                vision: false,
            });
            eprintln!(
                "(jeeves) eval: simulating a runtime restart (same home), carrying on with the next round"
            );
        }
        let session_id = turn.session_id.unwrap_or_else(|| "eval".to_string());
        let (sink, mut rx) = EventSink::channel();
        let message = expand_home(&turn.message, home);
        let task_request = if turn.resume_task {
            let id = task_id
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("resume_task requires a declared task"))?;
            Some((
                jeeves_protocol::methods::TASK_RESUME,
                serde_json::json!({"taskId": id, "reason": message}),
            ))
        } else if turn_index == 0 {
            task_id.as_ref().map(|id| {
                (
                    jeeves_protocol::methods::TASK_START,
                    serde_json::json!({"taskId": id, "message": message}),
                )
            })
        } else {
            None
        };
        let params = TurnStartParams {
            local_source_scope: None,
            request_id: None,
            session_id: Some(session_id),
            message,
            stream: Some(true),
            cwd: turn.cwd.as_deref().map(|text| expand_home(text, home)),
            attachments: None,
            tier: None,
        };
        let request = match task_request {
            None if params.session_id.as_deref() == Some(MAIN_SESSION) => Some((
                jeeves_protocol::methods::TURN_START,
                serde_json::to_value(&params)?,
            )),
            other => other,
        };
        let task_server = server.clone();
        let task = tokio::spawn(async move {
            if let Some((method, params)) = request {
                handle(
                    &task_server,
                    JsonRpcRequest {
                        jsonrpc: jeeves_protocol::JSONRPC_VERSION.into(),
                        id: RequestId::Number(0),
                        method: method.into(),
                        params: Some(params),
                    },
                    sink,
                )
                .await;
                Ok(())
            } else {
                run_turn(&task_server, params, RequestId::Number(0), &sink).await
            }
        });

        let mut deltas = 0usize;
        let mut turn_id = String::new();
        loop {
            let Some(frame) = rx.recv().await else {
                break;
            };
            let notification = match frame {
                Frame::Notification(notification) => notification,
                Frame::Response(jeeves_protocol::JsonRpcMessage::Error(error)) => {
                    anyhow::bail!("Eval control request failed: {}", error.error.message);
                }
                _ => continue,
            };
            match notification {
                ServerNotification::TurnStarted(started) => {
                    turn_id = started.turn_id.clone();
                    output.events.push("turnStarted".to_string());
                }
                ServerNotification::TextDelta(_) => {
                    deltas += 1;
                    output.events.push("textDelta".to_string());

                    if turn.interrupt_after_deltas.is_some_and(|n| deltas == n)
                        && !server.interrupt_turn(&turn_id)
                    {
                        anyhow::bail!("interrupt failed: turn {turn_id} is no longer running");
                    }
                }
                ServerNotification::ConsolidationCompleted(done) => {
                    output.consolidation_new_facts += done.new_facts;
                    output.events.push("consolidationCompleted".to_string());
                }
                ServerNotification::ToolStarted(started) => {
                    output.events.push("toolStarted".to_string());
                    output.events.push(format!("toolStarted:{}", started.tool));
                }
                ServerNotification::ToolDelta(delta) => {
                    if output.events.last().map(String::as_str) != Some("toolDelta") {
                        output.events.push("toolDelta".to_string());
                    }
                    let _ = delta;
                }
                ServerNotification::ToolCompleted(done) => {
                    output.tool_outputs.push(done.output.clone());
                    output.events.push("toolCompleted".to_string());
                    let status = match done.status {
                        jeeves_protocol::ToolStatus::Ok => "ok",
                        jeeves_protocol::ToolStatus::Error => "error",
                    };
                    output
                        .events
                        .push(format!("toolCompleted:{}:{status}", done.tool));
                }
                ServerNotification::ApprovalRequested(ask) => {
                    output.approvals += 1;
                    output.events.push("approvalRequested".to_string());
                    if let Some(script) = &turn.approval {
                        match script.answer.as_str() {
                            "yes" | "no" => {
                                let remember = match script.remember.as_deref() {
                                    Some("session") => jeeves_protocol::RememberScope::Session,
                                    Some("always") => jeeves_protocol::RememberScope::Always,
                                    _ => jeeves_protocol::RememberScope::Once,
                                };
                                let approved = script.answer == "yes";
                                if !server.answer_approval(
                                    &ask.turn_id,
                                    &ask.request_id,
                                    approved,
                                    remember,
                                ) {
                                    eprintln!(
                                        "(jeeves) eval: that question has expired (no longer waiting for an answer)"
                                    );
                                }
                            }
                            _ => {}
                        }
                    }
                }
                ServerNotification::TurnCompleted(done) => {
                    output.events.push("turnCompleted".to_string());
                    output.reply = done.reply;
                    output.iterations = done.iterations;
                    output.interrupted = done.meta.interrupted;
                    for call in &done.meta.tools {
                        output.tools.push(call.tool.clone());
                    }
                    break;
                }
                _ => {}
            }
        }
        task.await
            .map_err(|e| anyhow::anyhow!("the eval turn task crashed: {e}"))?
            .map_err(|e| anyhow::anyhow!("this turn did not get through: {}", e.message))?;

        if let Some(patch) = &turn.apply_patch {
            apply_config(&server, patch).await?;
            server.install_provider(Resolved {
                provider_id: "eval-mock".to_string(),
                client: recording.clone(),
                model: "eval-model".to_string(),
                small_model: "eval-small".to_string(),
                context_window: jeeves_provider::DEFAULT_CONTEXT_WINDOW,
                vision: false,
            });
        }
    }

    output.prompts = recording.prompts.lock().expect("lock").clone();

    if let Some(id) = &task_id {
        let view = protocol_call(&server, "task/get", serde_json::json!({ "taskId": id })).await?;
        let task = &view["task"];
        output.task_status = task["status"].as_str().map(str::to_string);
        let checks = task["checks"].as_array().cloned().unwrap_or_default();
        if !checks.is_empty() {
            output.task_checks_passed = Some(
                checks
                    .iter()
                    .all(|check| check["passed"] == serde_json::json!(true)),
            );
        }
        let artifacts = protocol_call(
            &server,
            "task/artifacts",
            serde_json::json!({ "taskId": id }),
        )
        .await?;
        output.task_artifacts = artifacts["artifacts"]
            .as_array()
            .map(|list| list.len())
            .unwrap_or(0);
    }
    Ok(output)
}

/// One JSON-RPC round trip through the real dispatch, returning the result body.
async fn protocol_call(
    server: &Server,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value> {
    let (sink, mut rx) = EventSink::channel();
    let request = JsonRpcRequest {
        jsonrpc: jeeves_protocol::JSONRPC_VERSION.to_string(),
        id: RequestId::Number(0),
        method: method.to_string(),
        params: Some(params),
    };
    handle(server, request, sink).await;
    while let Some(frame) = rx.recv().await {
        if let Frame::Response(message) = frame {
            return match message {
                jeeves_protocol::JsonRpcMessage::Response(response) => Ok(response.result),
                jeeves_protocol::JsonRpcMessage::Error(error) => {
                    anyhow::bail!("{method} was refused: {}", error.error.message)
                }
            };
        }
    }
    anyhow::bail!("{method} has no reply")
}

/// Create the case's task through `task/create` and hand back its id.
async fn create_case_task(
    server: &Server,
    spec: &scenario::ScenarioTask,
    scenario: &Scenario,
    home: &Path,
) -> Result<String> {
    let mut params = serde_json::json!({
        "title": spec.title,
        "sessionId": spec.session_id.as_deref().unwrap_or(MAIN_SESSION),
    });
    if let Some(goal) = &spec.goal_condition {
        params["goalCondition"] = serde_json::json!(goal);
    }
    if let Some(rounds) = spec.max_rounds {
        params["maxRounds"] = serde_json::json!(rounds);
    }
    if let Some(cwd) = &scenario.cwd {
        params["cwd"] = serde_json::json!(expand_home(cwd, home));
    }
    if !spec.acceptance.is_empty() {
        params["acceptance"] = serde_json::to_value(&spec.acceptance)?;
    }
    if !spec.code_checks.is_empty() {
        params["codeChecks"] = serde_json::to_value(&spec.code_checks)?;
    }
    if let Some(budget) = &spec.budget {
        params["budget"] = serde_json::to_value(budget)?;
    }
    let created = protocol_call(server, "task/create", params).await?;
    created["task"]["id"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| anyhow::anyhow!("task/create gave no id: {created}"))
}

/// Writes config through the real protocol — evals and the dashboard share the same
/// `config/write` path, so hot-reload verification is truly end-to-end.
async fn apply_config(server: &Server, patch: &serde_json::Value) -> Result<()> {
    let (sink, mut rx) = EventSink::channel();
    let request = JsonRpcRequest {
        jsonrpc: jeeves_protocol::JSONRPC_VERSION.to_string(),
        id: RequestId::Number(0),
        method: "config/write".to_string(),
        params: Some(serde_json::json!({"patch": patch})),
    };
    handle(server, request, sink).await;
    while let Some(frame) = rx.recv().await {
        if let Frame::Response(jeeves_protocol::JsonRpcMessage::Error(error)) = frame {
            anyhow::bail!("config/write was refused: {}", error.error.message);
        }
    }
    Ok(())
}

/// Deterministic evals: run all cases, print a table, write the report, **return the failure count** (0 = gate opens).
pub async fn run_deterministic(paths: &[PathBuf], report_home: &Path) -> Result<i32> {
    let scenarios = scenario::load_all(paths)?;
    if scenarios.is_empty() {
        anyhow::bail!(
            "no deterministic cases were loaded — check the path (evaluation/evals/deterministic/)"
        );
    }
    run_suite(
        scenarios,
        report_home,
        "deterministic eval",
        "deterministic",
    )
    .await
}

/// Replay evals: recordings whose contract is the **event sequence**.
///
/// Same runner, same assertions, different loader — a replay case is a `Scenario` by the time it
/// gets here (see `replay::ReplayCase::into_scenario`). What replay adds on top: the loader refuses
/// a case that declares no events, so "a replay that asserts nothing" cannot pass silently.
pub async fn run_replay(paths: &[PathBuf], report_home: &Path) -> Result<i32> {
    let cases = replay::load_all(paths)?;
    if cases.is_empty() {
        anyhow::bail!("no replay cases were loaded — check the path (evaluation/evals/replay/)");
    }
    let scenarios: Vec<scenario::Scenario> = cases
        .into_iter()
        .map(replay::ReplayCase::into_scenario)
        .collect();
    run_suite(scenarios, report_home, "replay eval", "replay").await
}

/// The one loop both suites share: temp home per case → run → score → print → report.
///
/// Extracted when replay arrived, for the reason that always applies to a second copy: the two
/// suites must fail the same way, print the same shapes, and write the same report schema.
async fn run_suite(
    scenarios: Vec<scenario::Scenario>,
    report_home: &Path,
    label: &str,
    report_kind: &str,
) -> Result<i32> {
    let mut passed = 0usize;
    let mut skipped = 0usize;
    let mut gaps = 0usize;
    let mut results: Vec<serde_json::Value> = Vec::new();

    for scenario in &scenarios {
        let missing = prereq_missing(scenario);
        if let Some(why) = missing {
            skipped += 1;
            println!(
                "  ⊙ {} {} (skipped: {why})",
                scenario.id, scenario.description
            );
            results.push(serde_json::json!({"id": scenario.id, "skipped": true}));
            continue;
        }
        let dir = tempfile::tempdir()?;
        let outcome = run_scenario(dir.path(), scenario).await;
        let completed = outcome.is_ok();
        let (verdict, ok) = match outcome {
            Ok(output) => {
                let verdict = score(&scenario.expect, &output);
                let ok = verdict.is_empty();
                (verdict, ok)
            }
            Err(error) => (vec![format!("could not run it: {error}")], false),
        };
        if let Some(gap) = scenario.known_gap.as_ref().filter(|_| completed) {
            if ok {
                println!(
                    "  ✗ {} {} (marked as known gap \"{gap}\" but it passes now — remove known_gap)",
                    scenario.id, scenario.description
                );
            } else {
                gaps += 1;
                println!(
                    "  ◌ {} {} (known gap: {gap})",
                    scenario.id, scenario.description
                );
                for reason in &verdict {
                    println!("      {reason}");
                }
            }
            results.push(serde_json::json!({
                "id": scenario.id, "passed": ok, "knownGap": gap, "reasons": verdict,
            }));
            continue;
        }
        if ok {
            passed += 1;
            println!("  ✓ {} {}", scenario.id, scenario.description);
        } else {
            println!("  ✗ {} {}", scenario.id, scenario.description);
            for reason in &verdict {
                println!("      {reason}");
            }
        }
        results.push(serde_json::json!({
            "id": scenario.id,
            "passed": ok,
            "reasons": verdict,
        }));
    }

    let failed = scenarios.len() - passed - skipped - gaps;
    let gap_note = if gaps > 0 {
        format!(" / {gaps} known gaps")
    } else {
        String::new()
    };
    println!(
        "{label}: {} passed / {} failed / {} skipped{gap_note} / {} total",
        passed,
        failed,
        skipped,
        scenarios.len()
    );
    report::write(
        report_home,
        report_kind,
        serde_json::json!({
            "passed": passed, "failed": failed, "skipped": skipped, "knownGaps": gaps,
            "total": scenarios.len(), "cases": results,
        }),
    );
    Ok(failed as i32)
}

/// Long-task benchmarks (P1): the same scripted harness, but the question is different.
///
/// Deterministic evals ask "is this behavior still correct" and block releases. This suite
/// asks "did autonomous task work get better or worse" — so it **records and never blocks**
/// (exit 0 even when cases fail). Two numbers come out separately:
///
///   * task success rate: cases that reached the outcome their own case file declares (all of them
///     declare `done` — acceptance passed on facts);
///   * resume rate: the subset tagged `recovery` (a turn is cut short, a fresh runtime opens on
///     the same home, a later turn finishes the task) that still reached that outcome.
///
/// Mixing the two would hide the thing worth watching: a change that keeps the happy path
/// working but breaks restarts would still look green.
pub async fn run_long(paths: &[PathBuf], report_home: &Path) -> Result<i32> {
    let scenarios = scenario::load_all(paths)?;
    if scenarios.is_empty() {
        anyhow::bail!("no long-task cases were loaded — check the path (evaluation/evals/long/)");
    }

    let mut passed = 0usize;
    let mut skipped = 0usize;
    let mut recovery_total = 0usize;
    let mut recovered = 0usize;
    let mut results: Vec<serde_json::Value> = Vec::new();

    for scenario in &scenarios {
        if let Some(why) = prereq_missing(scenario) {
            skipped += 1;
            println!(
                "  ⊙ {} {} (skipped: {why})",
                scenario.id, scenario.description
            );
            results.push(serde_json::json!({"id": scenario.id, "skipped": true}));
            continue;
        }
        if scenario.recovery {
            recovery_total += 1;
        }
        let dir = tempfile::tempdir()?;
        let outcome = run_scenario(dir.path(), scenario).await;
        let (verdict, ok) = match outcome {
            Ok(output) => {
                let verdict = score(&scenario.expect, &output);
                let ok = verdict.is_empty();
                (verdict, ok)
            }
            Err(error) => (vec![format!("could not run it: {error}")], false),
        };
        if ok {
            passed += 1;
            if scenario.recovery {
                recovered += 1;
            }
            println!("  ✓ {} {}", scenario.id, scenario.description);
        } else {
            println!("  ✗ {} {}", scenario.id, scenario.description);
            for reason in &verdict {
                println!("      {reason}");
            }
        }
        results.push(serde_json::json!({
            "id": scenario.id,
            "passed": ok,
            "recovery": scenario.recovery,
            "reasons": verdict,
        }));
    }

    let scored = scenarios.len() - skipped;
    let failed = scored - passed;
    let rate = if scored == 0 {
        0.0
    } else {
        passed as f64 / scored as f64
    };
    let recovery_rate = if recovery_total == 0 {
        0.0
    } else {
        recovered as f64 / recovery_total as f64
    };
    println!(
        "long-task benchmark: {} met / {} not met / {} skipped / {} total (success {:.0}%)",
        passed,
        failed,
        skipped,
        scored,
        rate * 100.0
    );
    println!(
        "resume after interruption: {}/{} ({:.0}%) — reopen the runtime, explicitly resume and verify the task",
        recovered,
        recovery_total,
        recovery_rate * 100.0
    );
    println!("The long-task benchmark only records; it never blocks a release (exit 0).");
    report::write(
        report_home,
        "long",
        serde_json::json!({
            "passed": passed, "failed": failed, "skipped": skipped, "total": scored,
            "success_rate": rate,
            "recovery": {
                "cases": recovery_total, "recovered": recovered, "rate": recovery_rate,
            },
            "cases": results,
        }),
    );
    Ok(0)
}

/// Why this case cannot run here (`None` = it can). A skip is honest, not a pass.
fn prereq_missing(scenario: &Scenario) -> Option<&'static str> {
    match scenario.prereq.as_deref() {
        Some("python3") if !runnable("python3", &["--version"]) => {
            Some("there is no usable python3 on this machine")
        }
        Some("sh") if !runnable("sh", &["-c", "exit 0"]) => {
            Some("there is no sh on this machine (the hook cases run shell commands)")
        }
        Some("sandbox") if !jeeves_tools::exec::sandbox_available() => {
            Some("there is no usable sandbox on this machine (sandbox-exec / bubblewrap)")
        }
        _ => None,
    }
}

/// Prerequisites must **actually run**, not just exist under the same PATH name.
///
/// Windows' `python3.exe` is often just the app-store placeholder: the file exists,
/// running it exits immediately, so "has python3" cases pass the check and then fail
/// inexplicably when starting the MCP server. Probing once is more honest than betting.
fn runnable(program: &str, args: &[&str]) -> bool {
    std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// The real-model path: the provider resolves from the environment (None when the key is missing; the caller decides to skip).
async fn server_from_env(home: &Path) -> Result<Option<Server>> {
    let mut settings = jeeves_config::Settings::from_env();
    settings.home = home.to_path_buf();
    let server = open_server(&settings).await?;
    Ok(server.resolved().map(|_| server))
}

async fn collect_turn(server: &Server, message: &str) -> Result<TurnOutput> {
    let (sink, mut rx) = EventSink::channel();
    let params = TurnStartParams {
        local_source_scope: None,
        request_id: None,
        session_id: Some("eval".to_string()),
        message: message.to_string(),
        stream: Some(true),
        cwd: None,
        attachments: None,
        tier: None,
    };
    let task_server = server.clone();
    let task =
        tokio::spawn(
            async move { run_turn(&task_server, params, RequestId::Number(0), &sink).await },
        );
    let mut output = TurnOutput::default();
    while let Some(frame) = rx.recv().await {
        let Frame::Notification(notification) = frame else {
            continue;
        };
        if let ServerNotification::TurnCompleted(done) = notification {
            output.reply = done.reply;
            output.iterations = done.iterations;
            break;
        }
    }
    task.await
        .map_err(|e| anyhow::anyhow!("the eval turn task crashed: {e}"))?
        .map_err(|e| anyhow::anyhow!("this round did not get through: {}", e.message))?;
    Ok(output)
}

/// judge: a real model answers one turn; a small model referees, scoring 0-10 by rubric.
/// The referee is not a contestant — the main model is tested, the cheap tier scores.
/// Needs a key; without one the whole group skips with an honest note (judge scores, doesn't block release).
/// Returns 0 always (unless no cases loaded at all).
pub async fn run_judge(paths: &[PathBuf], report_home: &Path) -> Result<i32> {
    let scenarios = scenario::load_judge(paths)?;
    if scenarios.is_empty() {
        anyhow::bail!("no judge cases were loaded — check the path (evaluation/evals/judge/)");
    }
    let Some(server) = server_from_env(report_home).await? else {
        println!(
            "the judge needs an API key (none configured in the environment); skipping the whole group — this does not block a release."
        );
        return Ok(0);
    };
    let resolved = server
        .resolved()
        .expect("resolved was just checked to exist above");
    let judge_model = judge_model(&resolved);
    println!(
        "judge: player {}, judge {} ({} cases)",
        resolved.model,
        judge_model,
        scenarios.len()
    );

    let mut scores: Vec<serde_json::Value> = Vec::new();
    let mut total = 0i64;
    for scenario in &scenarios {
        let output = collect_turn(&server, &scenario.message).await?;
        let verdict = judge::grade(
            resolved.client.as_ref(),
            &judge_model,
            scenario,
            &output.reply,
        )
        .await
        .map_err(|e| anyhow::anyhow!("the judging step of case {} failed: {e}", scenario.id))?;
        println!(
            "  {} {} → {}/10  {}",
            scenario.id, scenario.description, verdict.0, verdict.1
        );
        total += verdict.0;
        scores.push(serde_json::json!({
            "id": scenario.id,
            "score": verdict.0,
            "reason": verdict.1,
            "reply": output.reply,
        }));
    }
    if !scores.is_empty() {
        println!(
            "judge average: {:.1}/10",
            total as f64 / scores.len() as f64
        );
    }
    report::write(report_home, "judge", serde_json::json!({"cases": scores}));
    Ok(0)
}

#[cfg(test)]
mod recovery_tests {
    use super::*;

    #[tokio::test]
    async fn interrupted_task_requires_explicit_human_resume_after_restart() -> Result<()> {
        let cases = scenario::load_all(&[
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../evals/long/tasks.jsonl")
        ])?;
        let original = cases
            .into_iter()
            .find(|case| case.id == "recovery-interrupt-then-resume")
            .expect("Recovery fixture must exist");
        let mut no_task = original.clone();
        no_task.task = None;
        no_task.turns = Some(vec![original.turns.as_ref().unwrap()[1].clone()]);
        let home = tempfile::tempdir()?;
        let error = run_scenario(home.path(), &no_task).await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("resume_task requires a declared task")
        );
        for authorize in [false, true] {
            let mut case = original.clone();
            for turn in case
                .turns
                .as_mut()
                .unwrap()
                .iter_mut()
                .filter(|turn| turn.restart)
            {
                turn.resume_task = authorize;
            }
            let home = tempfile::tempdir()?;
            let output = run_scenario(home.path(), &case).await?;
            assert_eq!(
                output.task_status.as_deref(),
                Some(if authorize { "done" } else { "suspended" })
            );
            if authorize {
                assert!(score(&case.expect, &output).is_empty());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod release_boundary_tests {
    use super::*;
    #[tokio::test]
    async fn known_gap_cannot_hide_a_broken_case_and_report_io_cannot_change_the_verdict() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("suite.jsonl");
        let report_blocker = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(&path, serde_json::json!({"id":"bad-fixture","known_gap":"missing behavior","files":{"../outside":"fixture"},"message":"hi","responses":[{"text":"hi"}]}).to_string()).unwrap();
        assert_eq!(
            run_deterministic(std::slice::from_ref(&path), report_blocker.path())
                .await
                .unwrap(),
            1
        );
        std::fs::write(&path, serde_json::json!({"id":"good-fixture","files":{"note..txt":"fixture"},"message":"hi","responses":[{"text":"ok"}],"expect":{"reply_contains":["ok"]}}).to_string()).unwrap();
        assert_eq!(
            run_deterministic(&[path], report_blocker.path())
                .await
                .unwrap(),
            0
        );
    }
}
