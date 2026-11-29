//! Execute admitted occurrences and fence outbound side effects before publishing.
use super::{
    action,
    admission::{self, Claim, Route},
};
use crate::{EventSink, Server, narrow};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use jeeves_protocol::{
    BudgetView, ResponsibilityPlan, ResponsibilityReportsResponse, WeeklyReportView,
};
use jeeves_runtime::triggers::{self, Product};
use jeeves_state::responsibility_runs::{self as store, Work};
use std::time::Duration;

pub(crate) async fn reports(server: &Server, id: &str) -> Result<ResponsibilityReportsResponse> {
    let rows = store::list(&server.engine.pool, id).await?;
    let pending = server.sessions.approvals.lock().expect("approvals lock");
    let reports = rows
        .into_iter()
        .map(|r| {
            let approval = pending.get(&r.wake_key).and_then(|waiting| {
                waiting.values().find_map(|entry| {
                    let remaining = entry.remaining();
                    if remaining.is_zero() {
                        return None;
                    }
                    let mut request = entry.request.clone();
                    request.expires_in_ms = narrow(remaining.as_millis() as i64);
                    Some(request)
                })
            });
            WeeklyReportView {
                wake_key: r.wake_key,
                status: r.status,
                body: r.body,
                detail: r.detail,
                tools_used: r.tools_used,
                wall_ms: r.wall_ms,
                approval,
            }
        })
        .collect();
    Ok(ResponsibilityReportsResponse { reports })
}

pub(crate) async fn run(
    server: Server,
    sink: EventSink,
    mut stop: tokio::sync::watch::Receiver<bool>,
) -> Result<()> {
    while !*stop.borrow() {
        let now = Utc::now().timestamp_millis();
        match store::recover_before(&server.engine.pool, Some(now)).await {
            Ok(keys) => {
                for key in keys {
                    eprintln!("(jeeves) expired responsibility lease {key}; review required");
                }
            }
            Err(error) => eprintln!("(jeeves) responsibility lease recovery failed: {error}"),
        }
        match next_work(&server, &sink, now).await {
            Ok(true) => continue,
            Ok(false) => {}
            Err(error) => eprintln!("(jeeves) responsibility worker: {error}"),
        }
        tokio::select! {
            _ = stop.changed() => break,
            () = tokio::time::sleep(Duration::from_secs(2)) => {}
        }
    }
    Ok(())
}

async fn next_work(server: &Server, sink: &EventSink, now: i64) -> Result<bool> {
    if let Some(key) = super::periodic::unfinished(&server.engine.pool).await? {
        super::periodic::process(server, sink, &key).await?;
        return Ok(true);
    }
    if let Some(key) = triggers::pending(&server.engine.pool, "action")
        .await?
        .first()
    {
        action_run(server, sink, key).await?;
        return Ok(true);
    }
    let Some(work) = admission::take(&server.engine.pool, now).await? else {
        return Ok(false);
    };
    process(server, sink, &work).await?;
    Ok(true)
}

pub(crate) async fn process(server: &Server, sink: &EventSink, claim: &Claim) -> Result<()> {
    let work = &claim.work;
    match &claim.route {
        Route::Engine => super::periodic::process(server, sink, &work.wake_key).await,
        Route::Action => action_run(server, sink, &work.wake_key).await,
        Route::Invalid(reason) => {
            Ok(store::finish(&server.engine.pool, &work.wake_key, "review", reason, 0).await?)
        }
    }
}

async fn action_run(server: &Server, sink: &EventSink, key: &str) -> Result<()> {
    let frozen: String = sqlx::query_scalar(
        "SELECT input FROM trigger_executions WHERE wake_key=? AND kind='action'",
    )
    .bind(key)
    .fetch_one(&server.engine.pool)
    .await?;
    let work: Work = serde_json::from_str(&frozen)?;
    let plan: ResponsibilityPlan = serde_json::from_str(&work.plan_json)?;
    let budget: BudgetView = serde_json::from_str(&work.budget_json)?;
    let deadline = |start: i64| {
        budget.wall_ms.map_or(work.expires_ms, |wall| {
            work.expires_ms.min(start.saturating_add(i64::from(wall)))
        })
    };
    triggers::drive(&server.engine.pool, key, async {
        let start: i64 =
            sqlx::query_scalar("SELECT started_ms FROM trigger_executions WHERE wake_key=?")
                .bind(key)
                .fetch_one(&server.engine.pool)
                .await?;
        let remaining = deadline(start)
            .saturating_sub(Utc::now().timestamp_millis())
            .max(0) as u64;
        tokio::time::timeout(
            Duration::from_millis(remaining),
            prepare_output(server, &work, &plan, &budget),
        )
        .await
        .context(
            "Wall budget or responsibility deadline reached; check the action before retrying",
        )?
    })
    .await?;
    let mut tx = server.engine.pool.begin_with("BEGIN IMMEDIATE").await?;
    let Some(result) = triggers::project_on(&mut tx, key).await? else {
        return Ok(());
    };
    let start: i64 =
        sqlx::query_scalar("SELECT started_ms FROM trigger_executions WHERE wake_key=?")
            .bind(key)
            .fetch_one(&mut *tx)
            .await?;
    let end = deadline(start);
    let authorized:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM responsibility_runs a JOIN wake_inbox w ON w.source_key=a.wake_key JOIN responsibilities r ON r.id=a.responsibility_id WHERE a.wake_key=? AND a.status='preparing' AND w.state='pending' AND r.status='active' AND r.revision=w.responsibility_revision AND ?>unixepoch('subsec')*1000)")
        .bind(key).bind(end).fetch_one(&mut *tx).await?;
    let result = if !authorized && matches!(result, Product::Body { .. }) {
        Product::Blocked(
            "Authorization changed or the occurrence deadline expired before delivery".into(),
        )
    } else {
        result
    };
    let skipped = matches!(result, Product::Skipped(_));
    let staged = matches!(result, Product::Body { .. });
    match result {
        Product::Body { body, tools } => {
            admission::stage_output(&mut tx, key, &plan.delivery, &body, tools, end).await?
        }
        Product::Review(reason) => store::finish_on(&mut tx, key, "review", &reason, 0).await?,
        Product::Blocked(reason) | Product::Skipped(reason) => {
            let outcome = if skipped { "skipped" } else { "blocked" };
            sqlx::query(
                "UPDATE responsibility_runs SET outcome=? WHERE wake_key=? AND status='preparing'",
            )
            .bind(outcome)
            .bind(key)
            .execute(&mut *tx)
            .await?;
            store::finish_on(&mut tx, key, "draft", &reason, 0).await?;
        }
    }
    tx.commit().await?;
    if staged {
        super::periodic::process(server, sink, key).await?;
    }
    Ok(())
}

async fn prepare_output(
    server: &Server,
    work: &Work,
    plan: &ResponsibilityPlan,
    budget: &BudgetView,
) -> Result<Product> {
    let preflight = async {
        action::validate(plan, budget)?;
        action::preflight(server, plan)?;
        let adapter = action::find(&plan.action)?;
        ensure!(
            budget
                .tools
                .is_none_or(|limit| limit >= adapter.initial_tools),
            "Tool budget does not cover the action"
        );
        if adapter.uses_model {
            super::model::quota(server).await?;
        }
        anyhow::Ok(adapter)
    }
    .await;
    let adapter = match preflight {
        Ok(adapter) => adapter,
        Err(error) => return Ok(Product::Blocked(error.to_string())),
    };
    let at = match work.due_ms {
        Some(due) => {
            DateTime::from_timestamp_millis(due).context("Invalid occurrence timestamp")?
        }
        None => work.created_at.parse()?,
    };
    ensure!(
        store::active(
            &server.engine.pool,
            &work.wake_key,
            Utc::now().timestamp_millis()
        )
        .await?,
        "Responsibility changed or lost its lease before execution"
    );
    if adapter.initial_tools > 0 {
        store::record_tools(&server.engine.pool, &work.wake_key, adapter.initial_tools).await?;
    }
    let result = (adapter.run)(
        action::Input {
            server,
            at,
            wake_key: &work.wake_key,
            event: work.event_json.as_deref(),
            budget,
        },
        &plan.action.config,
    )
    .await?;
    Ok(match result.body {
        Some(body) => Product::Body {
            body,
            tools: result.tools_used,
        },
        None => {
            store::record_tools(&server.engine.pool, &work.wake_key, result.tools_used).await?;
            Product::Skipped("No matching records".into())
        }
    })
}
