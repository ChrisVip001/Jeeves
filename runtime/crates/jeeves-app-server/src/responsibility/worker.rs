//! Execute admitted occurrences and fence outbound side effects before publishing.
use super::action;
use crate::{EventSink, Server, narrow};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use jeeves_protocol::{
    BudgetView, ResponsibilityDelivery, ResponsibilityPlan, ResponsibilityReportsResponse,
    WeeklyReportView,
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
    let Some(work) = store::take(&server.pool, now).await? else {
        return Ok(false);
    };
    process(server, sink, &work).await?;
    Ok(true)
}

pub(crate) async fn process(server: &Server, sink: &EventSink, work: &Work) -> Result<()> {
    if sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM periodic_reminders WHERE wake_key=?)",
    )
    .bind(&work.wake_key)
    .fetch_one(&server.pool)
    .await?
    {
        return super::periodic::process(server, sink, &work.wake_key).await;
    }
    let started = Instant::now();
    let budget: BudgetView = serde_json::from_str(&work.budget_json)?;
    let remaining = (work.expires_ms - Utc::now().timestamp_millis()).max(0) as u64;
    let max_wall = budget
        .wall_ms
        .map_or(remaining, |limit| remaining.min(limit as u64));
    let execution = tokio::time::timeout(
        Duration::from_millis(max_wall),
        execute(
            server,
            sink,
            work,
            &budget,
            started + Duration::from_millis(max_wall),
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
    let (status, detail) = match result {
        Ok(Ok(outcome)) => outcome,
        Ok(Err(error)) => ("review", error.to_string()),
        Err(_) => (
            "review",
            "Wall budget or responsibility deadline reached; check delivery before retrying".into(),
        ),
    };
    let waiting = server
        .approvals
        .lock()
        .expect("approvals lock")
        .remove(&work.wake_key);
    if let Some(waiting) = waiting {
        for id in waiting.keys() {
            server.grants.pending_remove(&work.wake_key, id).await?;
        }
    }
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

async fn execute(
    server: &Server,
    sink: &EventSink,
    work: &Work,
    budget: &BudgetView,
    deadline: Instant,
) -> Result<(&'static str, String)> {
    let plan = if let Some(json) = &work.plan_json {
        serde_json::from_str(json)?
    } else {
        action::legacy_digest(work)?
    };
    execute_plan(server, sink, work, &plan, budget, deadline).await
}

async fn execute_plan(
    server: &Server,
    sink: &EventSink,
    work: &Work,
    plan: &ResponsibilityPlan,
    budget: &BudgetView,
    deadline: Instant,
) -> Result<(&'static str, String)> {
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
            return Ok(("blocked", error.to_string()));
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
    ensure!(Instant::now() < deadline, "Responsibility deadline reached");
    if let Some(body) = result.body.as_deref() {
        use crate::connector_settings::publish;
        if let Some((adapter, recipient)) = publish::resolve(&plan.delivery)? {
            let key = &work.wake_key;
            store::proposal(&server.pool, key, body, result.tools_used).await?;
            if !adapter.ready(&server.settings().home)? {
                return Ok((
                    "draft",
                    format!("Draft saved; {} delivery is disabled", adapter.label),
                ));
            }
            ensure!(
                budget.tools.is_none_or(|limit| limit > result.tools_used),
                "Tool budget does not cover delivery"
            );
            return adapter
                .send(
                    publish::Request {
                        server,
                        sink,
                        key,
                        recipient,
                        body,
                    },
                    Box::new(move || {
                        Box::pin(async move {
                            ensure!(Instant::now() < deadline, "Delivery deadline reached");
                            ensure!(
                                store::admit_send(&server.pool, key, Utc::now().timestamp_millis())
                                    .await?,
                                "Delivery is no longer authorized for this occurrence"
                            );
                            Ok(())
                        })
                    }),
                )
                .await;
        }
    }
    if let Some(body) = result
        .body
        .as_deref()
        .filter(|_| matches!(plan.delivery, ResponsibilityDelivery::Chat))
    {
        ensure!(
            store::deliver_chat(
                &server.pool,
                &work.wake_key,
                body,
                result.tools_used,
                Utc::now().timestamp_millis()
            )
            .await?,
            "Responsibility was stopped or revised before delivery"
        );
        return Ok(("confirmed", "Delivered in main chat".into()));
    }
    let (status, detail) = if result.body.is_some() {
        ("draft", "Private draft saved")
    } else {
        ("skipped", "No matching records")
    };
    store::outcome(
        &server.pool,
        &work.wake_key,
        status,
        detail,
        result.body.as_deref(),
        result.tools_used,
    )
    .await?;
    Ok((status, detail.into()))
}
