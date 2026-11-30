//! Validate acceptance, budget and external waits before admitting or restoring model work.
use crate::events::EventOutlet;
use crate::task_host::TaskHost;
use jeeves_protocol::{ErrorObject, codes};
use jeeves_state::TaskRow;
use jeeves_verification::verify::Acceptance;

pub async fn admit<H: TaskHost>(
    host: &H,
    sink: &dyn EventOutlet,
    task: &TaskRow,
) -> Result<Vec<Acceptance>, ErrorObject> {
    match preflight(host.pool(), task).await {
        Ok(acceptance) => Ok(acceptance),
        Err(reason) => {
            eprintln!("(jeeves) task {} admission stopped: {reason}", task.id);
            if let Ok(Some(current)) = host.tasks().get(&task.id).await {
                crate::task_host::notify(sink, &current, Some(&reason));
            }
            Err(ErrorObject {
                code: codes::INVALID_PARAMS,
                message: format!("Task execution stopped: {reason}"),
                data: None,
            })
        }
    }
}

pub async fn stop_recovery<H: TaskHost>(
    host: &H,
    sink: &dyn EventOutlet,
    row: &jeeves_state::CheckpointRow,
    reason: &str,
) {
    if let Err(error) = hold(host.pool(), row, reason).await {
        eprintln!("(jeeves) recovery review could not be committed: {error}");
        return;
    }
    if let Some(id) = &row.run_id
        && let Ok(Some(run)) = host.runs().get(id).await
        && let Ok(Some(task)) = host.tasks().get(&run.task_id).await
    {
        crate::task_host::notify(sink, &task, task.last_stop_reason.as_deref());
    }
}
/// Validate the public acceptance contract before creating the standalone task.
pub fn acceptance_json(json: &str) -> Result<String, String> {
    jeeves_verification::verify::parse_checked(json)?;
    let value: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    Ok(value.to_string())
}

pub fn validate(task: &TaskRow) -> Result<Vec<Acceptance>, String> {
    let acceptance = jeeves_verification::verify::parse_checked(&task.acceptance_json)?;
    if task.evidence_only {
        jeeves_verification::verify::check_evidence_only_acceptance(&acceptance)?;
    }
    if task.max_rounds < 1 {
        return Err("Task round limit must be greater than zero".into());
    }
    budget_remaining(task)?;
    Ok(acceptance)
}

pub fn task_budget(task: &TaskRow) -> Result<jeeves_protocol::BudgetView, String> {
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

pub fn budget_remaining(task: &TaskRow) -> Result<bool, String> {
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

pub async fn preflight(pool: &sqlx::SqlitePool, task: &TaskRow) -> Result<Vec<Acceptance>, String> {
    let result = validate_constraints(pool, task).await;
    if let Err(reason) = &result {
        jeeves_state::Tasks::new(pool.clone())
            .needs_attention(&task.id, reason)
            .await
            .map_err(|error| format!("{reason}; could not record admission stop: {error}"))?;
    }
    result
}

async fn validate_constraints(
    pool: &sqlx::SqlitePool,
    task: &TaskRow,
) -> Result<Vec<Acceptance>, String> {
    match validate(task) {
        Ok(acceptance) => {
            match jeeves_state::external_waits::ExternalWaits::new(pool.clone())
                .expired(&task.id)
                .await
            {
                Ok(false) => jeeves_state::usage::Usage::new(pool.clone())
                    .check_task_budget_evidence(&task.id)
                    .await
                    .map(|()| acceptance)
                    .map_err(|error| error.to_string()),
                Ok(true) => Err(
                    "Expected input did not arrive before its deadline; human review is required"
                        .into(),
                ),
                Err(error) => Err(format!("Cannot verify task input deadline: {error}")),
            }
        }
        Err(error) => Err(error),
    }
}
/// Charge known checkpoint token usage through the same cumulative accounting watermark.
pub async fn charge_checkpoint(
    pool: &sqlx::SqlitePool,
    row: &jeeves_state::CheckpointRow,
    usage: jeeves_provider::Usage,
) -> Result<(), String> {
    let Some(run_id) = &row.run_id else {
        return Ok(());
    };
    let run = jeeves_state::Runs::new(pool.clone())
        .for_turn(&row.turn_id)
        .await
        .map_err(|error| error.to_string())?
        .filter(|run| {
            run.id == *run_id
                && run
                    .session_id
                    .as_ref()
                    .is_none_or(|session| session == &row.session_id)
        })
        .ok_or("Checkpoint usage has no matching execution identity")?;
    if row.round_id.is_none() && run.rounds > 0 {
        return Err(
            "Legacy checkpoint has no accounting identity; existing spend needs review".into(),
        );
    }
    let round_id = row
        .round_id
        .clone()
        .unwrap_or_else(|| format!("legacy:{}", row.turn_id));
    let mut account = jeeves_state::Runs::new(pool.clone())
        .round_account(run_id, &round_id)
        .await
        .map_err(|error| error.to_string())?;
    if account.tokens_in >= usage.input_tokens && account.tokens_out >= usage.output_tokens {
        return Ok(());
    }
    account.tokens_in = account.tokens_in.max(usage.input_tokens);
    account.tokens_out = account.tokens_out.max(usage.output_tokens);
    jeeves_state::Runs::new(pool.clone())
        .account_round(run_id, &round_id, &account)
        .await
        .map_err(|error| error.to_string())
}

/// Legacy empty/partial objects mean zero omitted counters, not malformed counter values.
pub fn checkpoint_usage(json: &str) -> Result<jeeves_provider::Usage, String> {
    let fields: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(json).map_err(|error| format!("Invalid checkpoint usage: {error}"))?;
    let count = |name: &str| -> Result<i64, String> {
        match fields.get(name) {
            None => Ok(0),
            Some(value) => value.as_i64().filter(|value| *value >= 0).ok_or_else(|| {
                format!("Invalid checkpoint {name}: expected a nonnegative integer")
            }),
        }
    };
    Ok(jeeves_provider::Usage {
        incomplete: match fields.get("incomplete") {
            None => false,
            Some(value) => value
                .as_bool()
                .ok_or("Invalid checkpoint incomplete: expected a boolean")?,
        },
        input_tokens: count("input_tokens")?,
        output_tokens: count("output_tokens")?,
        cache_read_input_tokens: count("cache_read_input_tokens")?,
        cache_creation_input_tokens: count("cache_creation_input_tokens")?,
        prompt_tokens: 0,
    })
}

pub async fn hold(
    pool: &sqlx::SqlitePool,
    row: &jeeves_state::CheckpointRow,
    reason: &str,
) -> anyhow::Result<()> {
    let charged = match checkpoint_usage(&row.usage_json) {
        Ok(usage) => charge_checkpoint(pool, row, usage).await,
        Err(error) => Err(error),
    };
    let reason = match charged {
        Ok(()) => reason.to_string(),
        Err(error) => format!("{reason}; known checkpoint usage could not be charged: {error}"),
    };
    eprintln!("(jeeves) recovery stopped: {reason}");
    jeeves_state::Checkpoints::new(pool.clone())
        .review(&row.turn_id, row.run_id.as_deref(), &reason)
        .await
}

/// The round sees its full usage, including checkpointed spend. Credit only the
/// part of that same round already charged to the task's durable totals.
pub async fn active_limits(
    pool: &sqlx::SqlitePool,
    task_id: &str,
    run_id: &str,
    resume: Option<&jeeves_loop::Resume>,
) -> Result<Option<jeeves_loop::budget::RunLimits>, String> {
    let task = jeeves_state::Tasks::new(pool.clone())
        .get(task_id)
        .await
        .map_err(|e| format!("Cannot read task budget: {e}"))?
        .ok_or_else(|| "Task disappeared during execution".to_string())?;
    let budget = task_budget(&task)?;
    if budget.tokens.is_none() && budget.tools.is_none() && budget.wall_ms.is_none() {
        return Ok(None);
    }
    let charged = match resume {
        Some(point) => jeeves_state::Runs::new(pool.clone())
            .round_account(run_id, &point.round_id)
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
