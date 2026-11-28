use jeeves_loop::LoopResult;
use jeeves_state::TaskRow;
use sqlx::SqlitePool;

/// Checkpoint recovery and continuation observe the same round with identical operation keys.
pub async fn observe_round(
    pool: &SqlitePool,
    turn_id: &str,
    round_id: &str,
    cwd: Option<&std::path::Path>,
) -> Result<jeeves_verification::observe::Observation, String> {
    let rows: Vec<jeeves_state::operations::OperationRow> = sqlx::query_as(
        "SELECT * FROM tool_operations WHERE turn_id=? AND round_id=? ORDER BY rowid",
    )
    .bind(turn_id)
    .bind(round_id)
    .fetch_all(pool)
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
pub async fn restore_observation(
    pool: &SqlitePool,
    row: &jeeves_state::CheckpointRow,
) -> Result<(), String> {
    let (Some(run_id), Some(round_id)) = (&row.run_id, &row.round_id) else {
        return Ok(());
    };
    let run = jeeves_state::Runs::new(pool.clone())
        .for_turn(&row.turn_id)
        .await
        .map_err(|e| e.to_string())?
        .filter(|run| {
            run.id == *run_id && run.session_id.as_ref().is_none_or(|s| s == &row.session_id)
        })
        .ok_or("Cannot restore observation without the owning run")?;
    let task = jeeves_state::Tasks::new(pool.clone())
        .get(&run.task_id)
        .await
        .map_err(|e| e.to_string())?
        .ok_or("Task missing while restoring observation")?;
    let observation = observe_round(
        pool,
        &row.turn_id,
        round_id,
        task.cwd.as_deref().map(std::path::Path::new),
    )
    .await?;
    jeeves_verification::observe::Recorder {
        steps: &jeeves_state::Steps::new(pool.clone()),
        artifacts: &jeeves_state::Artifacts::new(pool.clone()),
        events: &jeeves_state::Events::new(pool.clone()),
        task_id: &task.id,
        run_id: Some(run_id),
    }
    .record(&observation)
    .await
}

/// What one round's accounting needs. A struct because the fields would otherwise be seven
/// positional parameters that all mean different things.
pub struct RoundCtx<'a> {
    pub commands: Option<std::sync::Arc<dyn jeeves_verification::verify::CommandRunner>>,
    pub task: Option<&'a TaskRow>,
    pub run_id: Option<&'a str>,
    pub acceptance: &'a [jeeves_verification::verify::Acceptance],
    /// Where acceptance paths resolve (the task's own directory, else this turn's).
    pub verify_root: Option<std::path::PathBuf>,
    pub research: Option<Result<(), &'static str>>,
    /// When this round started, for the wall-clock spend.
    pub started: std::time::Instant,
    pub wall_offset_ms: i64,
}

/// Record one round and measure it. Returns the verdicts (empty = nothing objective to check).
///
/// Cost: N `stat`s + one INSERT batch, no model call. When a condition fails this saves the
/// judge call the old flow would have spent being talked into "done".
pub async fn account_round(
    pool: &SqlitePool,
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
        steps: &jeeves_state::Steps::new(pool.clone()),
        artifacts: &jeeves_state::Artifacts::new(pool.clone()),
        events: &jeeves_state::Events::new(pool.clone()),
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
    jeeves_state::Runs::new(pool.clone())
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
        jeeves_verification::verify::Verifier {
            run_id: run_id.to_string(),
            root: ctx.verify_root,
            steps: jeeves_state::Steps::new(pool.clone()).clone(),
            task_id: task.id.clone(),
            receipts: jeeves_state::Receipts::new(pool.clone()),
            commands: ctx.commands,
        }
        .run(ctx.acceptance)
        .await
    };

    for (condition, check) in ctx.acceptance.iter().zip(&mut checks) {
        if matches!(
            condition,
            jeeves_verification::verify::Acceptance::ResearchEvidence
        ) && let Some(research) = ctx.research
        {
            check.passed = research.is_ok();
            check.detail = match research {
                Ok(()) => {
                    format!(
                        "All required excerpts recorded; rendered report SHA-256 {}",
                        jeeves_state::ledger::digest_of(result.reply.as_bytes())
                    )
                }
                Err(detail) => detail.into(),
            };
        }
    }
    Ok(checks)
}

pub(super) async fn record_checks(
    conn: &mut sqlx::SqliteConnection,
    task: &TaskRow,
    run: &str,
    round: &str,
    checks: &[jeeves_verification::verify::CheckResult],
) -> anyhow::Result<()> {
    if checks.is_empty() {
        return Ok(());
    }
    let views: Vec<_> = checks.iter().map(|c| c.view()).collect();
    let json = serde_json::to_string(&views)?;
    let files: Vec<_> = checks.iter().filter_map(|c| c.artifact.clone()).collect();
    jeeves_state::verification::Verifications::record_on(
        conn,
        &task.id,
        run,
        round,
        &task.acceptance_json,
        &json,
        &files,
    )
    .await?;
    let detail = jeeves_verification::verify::failure_summary(checks)
        .unwrap_or_else(|| "All acceptance checks passed".into());
    jeeves_state::Events::append_on(conn, &task.id, Some(run), "verify", Some(&detail)).await?;
    Ok(())
}

pub(super) async fn commit_checks(
    ctx: &crate::driver::TaskRounds<'_>,
    round: &str,
    checks: &[jeeves_verification::verify::CheckResult],
) -> anyhow::Result<()> {
    if checks.is_empty() {
        return Ok(());
    }
    let mut tx = ctx.pool.begin_with("BEGIN IMMEDIATE").await?;
    record_checks(
        &mut tx,
        ctx.task
            .ok_or_else(|| anyhow::anyhow!("Missing verified task"))?,
        ctx.run_id
            .ok_or_else(|| anyhow::anyhow!("Missing verified run"))?,
        round,
        checks,
    )
    .await?;
    tx.commit().await?;
    Ok(())
}
