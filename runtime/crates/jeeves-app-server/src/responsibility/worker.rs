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
use jeeves_state::responsibility_runs::{self as store, Work};
use std::time::{Duration, Instant};

pub(crate) async fn reports(server: &Server, id: &str) -> Result<ResponsibilityReportsResponse> {
    let rows = store::list(&server.pool, id).await?;
    let pending = server.approvals.lock().expect("approvals lock");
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
        match store::recover_before(&server.pool, Some(now)).await {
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
    if let Some(key) = super::periodic::unfinished(&server.pool).await? {
        super::periodic::process(server, sink, &key).await?;
        return Ok(true);
    }
    let Some(work) = admission::take(&server.pool, now).await? else {
        return Ok(false);
    };
    process(server, sink, &work).await?;
    Ok(true)
}

pub(crate) async fn process(server: &Server, sink: &EventSink, claim: &Claim) -> Result<()> {
    let work = &claim.work;
    let plan = match &claim.route {
        Route::Engine => return super::periodic::process(server, sink, &work.wake_key).await,
        Route::Adapter(plan) => plan,
        Route::Invalid(reason) => {
            eprintln!(
                "(jeeves) responsibility {} needs review: {reason}",
                work.wake_key
            );
            return Ok(store::finish(&server.pool, &work.wake_key, "review", reason, 0).await?);
        }
    };
    let started = Instant::now();
    let budget: BudgetView = serde_json::from_str(&work.budget_json)?;
    let remaining = (work.expires_ms - Utc::now().timestamp_millis()).max(0) as u64;
    let max_wall = budget
        .wall_ms
        .map_or(remaining, |limit| remaining.min(limit as u64));
    let execution = tokio::time::timeout(
        Duration::from_millis(max_wall),
        prepare_output(
            server,
            work,
            plan,
            &budget,
            Utc::now()
                .timestamp_millis()
                .saturating_add(max_wall as i64),
        ),
    );
    tokio::pin!(execution);
    let result = loop {
        tokio::select! {
            result = &mut execution => break result,
            () = tokio::time::sleep(Duration::from_secs(10)) => {
                if !store::heartbeat(&server.pool, &work.wake_key, Utc::now().timestamp_millis()).await? {
                    break Ok(Err(anyhow::anyhow!("Execution lease lost, responsibility changed, or no progress; review required")));
                }
            }
        }
    };
    let detail = match result {
        Ok(Ok(true)) => return super::periodic::process(server, sink, &work.wake_key).await,
        Ok(Ok(false)) => return Ok(()),
        Ok(Err(error)) => error.to_string(),
        Err(_) => {
            "Wall budget or responsibility deadline reached; check the action before retrying"
                .into()
        }
    };
    let status = "review";
    store::finish(
        &server.pool,
        &work.wake_key,
        status,
        &detail,
        narrow(started.elapsed().as_millis() as i64),
    )
    .await?;
    eprintln!(
        "(jeeves) responsibility {}: {status} — {detail}",
        work.wake_key
    );
    Ok(())
}

async fn prepare_output(
    server: &Server,
    work: &Work,
    plan: &ResponsibilityPlan,
    budget: &BudgetView,
    deadline: i64,
) -> Result<bool> {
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
        Err(error) => {
            store::outcome(
                &server.pool,
                &work.wake_key,
                "blocked",
                &error.to_string(),
                None,
                0,
            )
            .await?;
            return Ok(false);
        }
    };
    let at = match work.due_ms {
        Some(due) => {
            DateTime::from_timestamp_millis(due).context("Invalid occurrence timestamp")?
        }
        None => work.created_at.parse()?,
    };
    ensure!(
        store::active(&server.pool, &work.wake_key, Utc::now().timestamp_millis()).await?,
        "Responsibility changed or lost its lease before execution"
    );
    if adapter.initial_tools > 0 {
        store::record_tools(&server.pool, &work.wake_key, adapter.initial_tools).await?;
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
    ensure!(
        Utc::now().timestamp_millis() < deadline,
        "Responsibility deadline reached"
    );
    if let Some(body) = result.body {
        admission::stage_output(
            &server.pool,
            &work.wake_key,
            &plan.delivery,
            &body,
            result.tools_used,
            deadline,
        )
        .await?;
        return Ok(true);
    }
    store::outcome(
        &server.pool,
        &work.wake_key,
        "skipped",
        "No matching records",
        None,
        result.tools_used,
    )
    .await?;
    Ok(false)
}
