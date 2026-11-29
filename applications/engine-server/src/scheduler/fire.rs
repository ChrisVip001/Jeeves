//! Bind a schedule slot to a general Engine run and project its frozen output into the outbox.
use super::{Delivery, Job, append_run_log, run_log_line};
use crate::{EventSink, Server};
use anyhow::{Context, Result};
use chrono::NaiveDateTime;
use jeeves_runtime::triggers::{self, Product};
use jeeves_state::{
    NewTask, TaskStatus, Tasks,
    admission::TaskRunAdmission,
    schedule_completions::{ScheduleCompletion, ScheduleCompletions},
};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct Occurrence {
    job: Job,
    at: NaiveDateTime,
    notify: bool,
    target: Option<String>,
}

pub(super) async fn skipped(
    server: &Server,
    name: &str,
    at: NaiveDateTime,
    reason: &str,
) -> Result<()> {
    let minute = at.format("%Y-%m-%dT%H:%M").to_string();
    sqlx::query(
        "INSERT INTO schedule_skips(name,minute,reason) VALUES(?,?,?) ON CONFLICT DO NOTHING",
    )
    .bind(name)
    .bind(&minute)
    .bind(reason)
    .execute(&server.engine.pool)
    .await?;
    eprintln!("(jeeves) schedule {name} at {minute}: {reason}");
    Ok(())
}

pub(super) async fn fire(server: &Server, job: &Job, at: NaiveDateTime) -> Result<()> {
    let minute = at.format("%Y-%m-%dT%H:%M").to_string();
    let key = format!("schedule:{}:{minute}", job.name);
    let session = format!("schedule:{}", job.name);
    let cwd = crate::turn::session_cwd(server, &session).await;
    let once = job.run_at.map(super::once::key);
    let delivery = match job.delivery {
        Delivery::Outbox => "outbox",
        Delivery::Notify => "notify",
        Delivery::Quiet => "quiet",
    };
    jeeves_state::Schedules::new(server.engine.pool.clone())
        .ensure(&job.name, job.catch_up, delivery)
        .await?;
    let mut tx = server.engine.pool.begin_with("BEGIN IMMEDIATE").await?;
    if !ScheduleCompletions::admit_on(&mut tx, &job.name, &minute, &job.prompt, once.as_deref())
        .await?
    {
        let reason:String=sqlx::query_scalar("SELECT CASE WHEN EXISTS(SELECT 1 FROM wake_inbox WHERE source_key=?) OR last_fired_minute=? THEN 'Occurrence already admitted'
            WHEN claimed_minute IS NOT NULL AND claimed_minute<>? THEN 'Previous occurrence still owns this schedule: '||claimed_minute ELSE 'One-shot declaration changed or no longer exists' END FROM schedule_state WHERE name=?")
            .bind(&key).bind(&minute).bind(&minute).bind(&job.name).fetch_one(&mut *tx).await?;
        tx.rollback().await?;
        skipped(server, &job.name, at, &reason).await?;
        return Ok(());
    }
    let notifier = server.notifier();
    let occurrence = Occurrence {
        job: job.clone(),
        at,
        notify: job.delivery == Delivery::Notify && notifier.is_some(),
        target: notifier.as_ref().and_then(|n| n.delivery_target()),
    };
    triggers::bind(&mut tx, &key, "cron", &serde_json::to_string(&occurrence)?).await?;
    Tasks::insert(
        &mut tx,
        NewTask {
            id: &key,
            session_id: Some(&session),
            title: &job.prompt,
            goal_condition: None,
            goal_draft: None,
            acceptance_json: "[]",
            budget_json: "{}",
            cwd: cwd.as_deref().and_then(std::path::Path::to_str),
            max_rounds: 1,
            tier: None,
        },
        None,
    )
    .await?;
    let input = crate::turn::initial::StartInput::new(cwd.as_deref(), None, None);
    jeeves_runtime::lifecycle::admit_on(
        &mut tx,
        TaskRunAdmission {
            task_id: &key,
            turn_id: &key,
            run_id: &key,
            session_id: &session,
            expected_status: TaskStatus::Pending,
            lease_owner: None,
            notify_requested: false,
            notify_target: None,
        },
        &job.prompt,
        &serde_json::to_string(&input)?,
    )
    .await?;
    tx.commit().await?;
    process(server, &key).await
}

pub(super) async fn recover(server: &Server) -> Result<()> {
    for key in triggers::pending(&server.engine.pool, "cron").await? {
        if let Err(error) = process(server, &key).await {
            eprintln!("(jeeves) schedule {key}: {error}");
        }
    }
    Ok(())
}

async fn process(server: &Server, key: &str) -> Result<()> {
    let frozen: String =
        sqlx::query_scalar("SELECT input FROM trigger_executions WHERE wake_key=? AND kind='cron'")
            .bind(key)
            .fetch_one(&server.engine.pool)
            .await?;
    let Occurrence {
        job,
        at,
        notify,
        target,
    } = serde_json::from_str(&frozen)?;
    let minute = at.format("%Y-%m-%dT%H:%M").to_string();
    triggers::drive(&server.engine.pool,key,async {
        if let Err(reason) = server.home_capacity().await { return Ok(Product::Blocked(reason)); }
        let cp=server.engine.checkpoints.get(key).await?.context("Missing cron checkpoint")?;
        crate::resume::resume_turn(server,&EventSink::channel().0,cp,None).await;
        let (reply,reason):(Option<String>,Option<String>)=sqlx::query_as("SELECT e.completed_reply,t.last_stop_reason FROM trigger_executions e JOIN agent_tasks t ON t.id=e.wake_key WHERE e.wake_key=?")
            .bind(key).fetch_one(&server.engine.pool).await?;
        Ok(match reply {
            Some(body)=>Product::Body{body,tools:0},
            None=>Product::Review(reason.unwrap_or_else(||"No completed run receipt; review the scheduled task".into())),
        })
    }).await?;
    let mut tx = server.engine.pool.begin_with("BEGIN IMMEDIATE").await?;
    let Some(result) = triggers::project_on(&mut tx, key).await? else {
        return Ok(());
    };
    let (status, detail, reply) = match result {
        Product::Body { body, .. }
            if body.trim().is_empty() || body.trim().eq_ignore_ascii_case("no_reply") =>
        {
            ("empty", "Empty response or NO_REPLY".into(), String::new())
        }
        Product::Body { body, .. } => ("produced", String::new(), body),
        Product::Skipped(reason) => ("empty", reason, String::new()),
        Product::Blocked(reason) | Product::Review(reason) => {
            ("needs_attention", reason, String::new())
        }
    };
    if status == "needs_attention" {
        jeeves_state::Checkpoints::review_on(&mut tx, key, Some(key), &detail).await?;
    }
    let file = (status == "produced" && job.delivery != Delivery::Quiet)
        .then(|| format!("schedule-{}-{}.md", job.name, at.format("%Y%m%d-%H%M")));
    let body = if file.is_some() {
        format!(
            "# {}\n\n_scheduled for {} on cron '{}' _\n\n## Request\n\n{}\n\n## Answer\n\n{}\n",
            job.name,
            at.format("%Y-%m-%d %H:%M"),
            job.cron,
            job.prompt,
            reply
        )
    } else {
        String::new()
    };
    ScheduleCompletions::settle_on(
        &mut tx,
        ScheduleCompletion {
            name: &job.name,
            minute: &minute,
            status,
            detail: &detail,
            output: &body,
            preview: if status == "produced" {
                reply.trim()
            } else {
                &detail
            },
            output_path: file.as_deref(),
            notify_requested: notify && status != "empty",
            notify_target: target.as_deref(),
        },
    )
    .await?;
    tx.commit().await?;
    server.flush_completion_notices().await;
    let delivered = ScheduleCompletions::new(server.engine.pool.clone())
        .output_delivered(&job.name, &minute)
        .await?;
    append_run_log(
        &server.settings().home,
        &run_log_line(
            &job.name,
            &minute,
            if status == "produced" { "ok" } else { status },
            &detail,
            reply.chars().count(),
            delivered,
        ),
    );
    anyhow::ensure!(
        status != "needs_attention",
        "Schedule '{}' requires review: {detail}",
        job.name
    );
    Ok(())
}
