use crate::Server;
use jeeves_loop::LoopResult;
use jeeves_state::TaskRow;

/// What this turn decided about the task it was carrying. The *facts* decided it (acceptance,
/// budget, contradictions); this enum is just the verdict travelling to the one place that
/// writes it down.
#[derive(Debug, Clone)]
pub(crate) enum TaskDecision {
    /// Acceptance passed (or there was nothing objective to check) and nothing objected.
    Done,
    /// A machine may not settle this: verification failed, budget spent, side effect unlanded.
    /// The task stays **open** — a human can continue or cancel it.
    NeedsAttention(String),
    WaitingForJobs(Vec<String>),
    WaitingForInput(String),
    /// The loop's own verdict: not achievable, or the round cap was reached.
    Failed(String),
}

/// Checkpoint recovery and continuation observe the same round with identical operation keys.
pub(crate) async fn observe_round(
    server: &Server,
    turn_id: &str,
    round_id: &str,
    cwd: Option<&std::path::Path>,
) -> Result<jeeves_verification::observe::Observation, String> {
    let rows: Vec<jeeves_state::operations::OperationRow> = sqlx::query_as(
        "SELECT * FROM tool_operations WHERE turn_id=? AND round_id=? ORDER BY rowid",
    )
    .bind(turn_id)
    .bind(round_id)
    .fetch_all(&server.pool)
    .await
    .map_err(|e| e.to_string())?;
    let calls = rows
        .into_iter()
        .zip(1..)
        .filter(|(op, _)| {
            !matches!(
                op.evidence_status(),
                "intent" | "not_executed" | "historical_unverified"
            )
        })
        .map(|(op, seq)| {
            Ok(jeeves_verification::observe::SettledCall {
                seq,
                tool: op.tool,
                input: serde_json::from_str(&op.input_json)?,
                success: op.status == "succeeded",
                output: op
                    .output_preview
                    .or(op.evidence)
                    .or(op.output_digest)
                    .unwrap_or_default(),
            })
        })
        .collect::<Result<Vec<_>, serde_json::Error>>()
        .map_err(|e| e.to_string())?;
    Ok(jeeves_verification::observe::observe(
        &calls,
        &format!("{turn_id}:{round_id}"),
        cwd,
    ))
}

/// Publish already settled work before a recovered turn can pause on a later uncertain effect.
pub(crate) async fn restore_observation(
    server: &Server,
    row: &jeeves_state::CheckpointRow,
) -> Result<(), String> {
    let (Some(run_id), Some(round_id)) = (&row.run_id, &row.round_id) else {
        return Ok(());
    };
    let run = server
        .runs
        .for_turn(&row.turn_id)
        .await
        .map_err(|e| e.to_string())?
        .filter(|run| {
            run.id == *run_id && run.session_id.as_ref().is_none_or(|s| s == &row.session_id)
        })
        .ok_or("Cannot restore observation without the owning run")?;
    let task = server
        .tasks
        .get(&run.task_id)
        .await
        .map_err(|e| e.to_string())?
        .ok_or("Task missing while restoring observation")?;
    let observation = observe_round(
        server,
        &row.turn_id,
        round_id,
        task.cwd.as_deref().map(std::path::Path::new),
    )
    .await?;
    jeeves_verification::observe::Recorder {
        steps: &server.steps,
        artifacts: &server.artifacts,
        events: &server.events,
        task_id: &task.id,
        run_id: Some(run_id),
    }
    .record(&observation)
    .await
}

/// What one round's accounting needs. A struct because the fields would otherwise be seven
/// positional parameters that all mean different things.
pub(crate) struct RoundCtx<'a> {
    pub(crate) tool_ctx: jeeves_tools::ToolCtx,
    pub(crate) task: Option<&'a TaskRow>,
    pub(crate) run_id: Option<&'a str>,
    pub(crate) acceptance: &'a [jeeves_verification::verify::Acceptance],
    /// Where acceptance paths resolve (the task's own directory, else this turn's).
    pub(crate) verify_root: Option<std::path::PathBuf>,
    pub(crate) research_complete: Option<bool>,
    /// When this round started, for the wall-clock spend.
    pub(crate) started: std::time::Instant,
    pub(crate) wall_offset_ms: i64,
}

/// Record one round and measure it. Returns the verdicts (empty = nothing objective to check).
///
/// Cost: N `stat`s + one INSERT batch, no model call. When a condition fails this saves the
/// judge call the old flow would have spent being talked into "done".
pub(crate) async fn account_round(
    server: &Server,
    ctx: RoundCtx<'_>,
    observation: &jeeves_verification::observe::Observation,
    result: &LoopResult,
) -> Result<Vec<jeeves_verification::verify::CheckResult>, String> {
    let Some(task) = ctx.task else {
        return Ok(Vec::new());
    };

    let run_id = ctx.run_id.ok_or_else(|| {
        format!(
            "task {} has no run; accounting cannot be committed",
            task.id
        )
    })?;

    let recorded = jeeves_verification::observe::Recorder {
        steps: &server.steps,
        artifacts: &server.artifacts,
        events: &server.events,
        task_id: &task.id,
        run_id: Some(run_id),
    }
    .record(observation)
    .await;

    let wall_ms = ctx
        .wall_offset_ms
        .saturating_add(ctx.started.elapsed().as_millis().min(i64::MAX as u128) as i64);
    let ok = observation.steps.iter().filter(|step| step.ok).count() as i64;
    let account = jeeves_state::runs::RoundAccount {
        tokens_in: result.usage.input_tokens,
        tokens_out: result.usage.output_tokens,
        tools_ok: ok,
        tools_failed: observation.steps.len() as i64 - ok,
        wall_ms,
    };
    server
        .runs
        .account_round(run_id, &result.round_id, &account)
        .await
        .map_err(|e| format!("round accounting failed: {e}"))?;

    recorded.map_err(|error| {
        format!(
        "Task observation could not be recorded: {error}; review the completed work before retrying"
    )
    })?;

    let mut checks = if ctx.acceptance.is_empty() {
        Vec::new()
    } else {
        let commands = server.check_runner(
            ctx.tool_ctx,
            ctx.verify_root.as_deref(),
            crate::task::worktree::owned(&server.settings().home, Some(task)),
        );
        jeeves_verification::verify::Verifier {
            run_id: run_id.to_string(),
            root: ctx.verify_root,
            steps: server.steps.clone(),
            task_id: task.id.clone(),
            receipts: jeeves_state::Receipts::new(server.pool.clone()),
            commands: Some(commands),
        }
        .run(ctx.acceptance)
        .await
    };

    for (condition, check) in ctx.acceptance.iter().zip(&mut checks) {
        if matches!(
            condition,
            jeeves_verification::verify::Acceptance::ResearchEvidence
        ) && let Some(complete) = ctx.research_complete
        {
            check.passed = complete;
            check.detail = if complete {
                format!(
                    "All required excerpts recorded; rendered report SHA-256 {}",
                    jeeves_state::ledger::digest_of(result.reply.as_bytes())
                )
            } else {
                jeeves_research_pack::INCOMPLETE.into()
            };
        }
    }
    if !checks.is_empty() {
        let views: Vec<_> = checks.iter().map(|check| check.view()).collect();
        let json = serde_json::to_string(&views)
            .map_err(|error| format!("Acceptance results could not be serialized: {error}"))?;
        let files: Vec<_> = checks
            .iter()
            .filter_map(|check| check.artifact.clone())
            .collect();
        jeeves_state::verification::Verifications::new(server.pool.clone())
            .record(
                &task.id,
                run_id,
                &result.round_id,
                &task.acceptance_json,
                &json,
                &files,
            )
            .await
            .map_err(|error| format!("Acceptance evidence could not be committed: {error}"))?;
        let detail = if jeeves_verification::verify::all_passed(&checks) {
            Some("All acceptance checks passed".to_string())
        } else {
            jeeves_verification::verify::failure_summary(&checks)
        };
        if let Err(e) = server
            .events
            .append(&task.id, Some(run_id), "verify", detail.as_deref())
            .await
        {
            eprintln!("(jeeves) acceptance event not recorded: {e}");
        }
    }
    Ok(checks)
}

/// Did this task already spend past one of its caps? One row read, a few comparisons.
///
/// Reaching the cap counts as over it: the next round would spend more, and the whole point of
/// a cap is to stop **before** the money is gone, not after.
pub(crate) fn budget_overrun(task: &TaskRow) -> Option<String> {
    budget_remaining(task).err()
}

fn task_budget(task: &TaskRow) -> Result<jeeves_protocol::BudgetView, String> {
    let budget: jeeves_protocol::BudgetView =
        serde_json::from_str(&task.budget_json).map_err(|e| format!("Invalid task budget: {e}"))?;
    for (name, value) in [
        ("wallMs", budget.wall_ms),
        ("tokens", budget.tokens),
        ("tools", budget.tools),
    ] {
        if value.is_some_and(|value| value <= 0) {
            return Err(format!(
                "Invalid task budget {name}: the cap must be greater than zero"
            ));
        }
    }
    Ok(budget)
}

pub(crate) fn budget_remaining(task: &TaskRow) -> Result<bool, String> {
    let budget = task_budget(task)?;
    let mut over = Vec::new();
    if let Some(cap) = budget.wall_ms
        && task.spent_wall_ms >= cap as i64
    {
        over.push(format!(
            "elapsed {:.1}s (cap {:.1}s)",
            task.spent_wall_ms as f64 / 1000.0,
            cap as f64 / 1000.0
        ));
    }
    if let Some(cap) = budget.tokens
        && task.spent_tokens >= cap as i64
    {
        over.push(format!("tokens {} (cap {})", task.spent_tokens, cap));
    }
    if let Some(cap) = budget.tools
        && task.spent_tools >= cap as i64
    {
        over.push(format!("tool calls {} (cap {})", task.spent_tools, cap));
    }
    if over.is_empty() {
        Ok(budget.wall_ms.is_some() || budget.tokens.is_some() || budget.tools.is_some())
    } else {
        Err(format!("Over budget: {}", over.join("; ")))
    }
}

/// The round sees its full usage, including checkpointed spend. Credit only the
/// part of that same round already charged to the task's durable totals.
pub(super) async fn active_limits(
    server: &Server,
    run: &jeeves_state::RunRow,
    resume: Option<&jeeves_loop::Resume>,
) -> Result<Option<jeeves_loop::budget::RunLimits>, String> {
    let task = server
        .tasks
        .get(&run.task_id)
        .await
        .map_err(|e| format!("Cannot read task budget: {e}"))?
        .ok_or_else(|| "Task disappeared during execution".to_string())?;
    let budget = task_budget(&task)?;
    if budget.tokens.is_none() && budget.tools.is_none() && budget.wall_ms.is_none() {
        return Ok(None);
    }
    let charged = match resume {
        Some(point) => server
            .runs
            .round_account(&run.id, &point.round_id)
            .await
            .map_err(|e| format!("Cannot read checkpoint accounting: {e}"))?,
        None => Default::default(),
    };
    let remaining = |cap: i32, spent: i64, credit: i64| {
        i64::from(cap)
            .saturating_sub(spent.saturating_sub(credit).max(0))
            .max(0)
    };
    Ok(Some(jeeves_loop::budget::RunLimits {
        tokens: budget.tokens.map(|cap| {
            remaining(
                cap,
                task.spent_tokens,
                charged.tokens_in.saturating_add(charged.tokens_out),
            )
        }),
        tools: budget.tools.map(|cap| {
            remaining(
                cap,
                task.spent_tools,
                charged.tools_ok.saturating_add(charged.tools_failed),
            ) as usize
        }),
        deadline: budget.wall_ms.map(|cap| {
            tokio::time::Instant::now()
                + std::time::Duration::from_millis(remaining(cap, task.spent_wall_ms, 0) as u64)
        }),
    }))
}
