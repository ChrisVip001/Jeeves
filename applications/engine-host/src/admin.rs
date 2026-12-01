//! Workbench administration reads: schedules, approval audit and usage rollups.
//!
//! These are product-facing views over persistent state. They report storage failures honestly
//! with an empty result rather than turning a panel refresh into a failed turn.

use jeeves_protocol::{
    ApprovalLogEntry, ApprovalLogResponse, ScheduleChangeResponse, ScheduleJob,
    ScheduleListResponse, ScheduleRemoveParams, ScheduleSaveParams, UsageByModel,
    UsageSummaryParams, UsageSummaryResponse,
};
use sqlx::sqlite::SqlitePool;
use std::path::Path;

pub async fn schedule_list(pool: &SqlitePool, home: &Path) -> ScheduleListResponse {
    let mut error: Option<String> = None;
    let state = match jeeves_state::Schedules::new(pool.clone()).list().await {
        Ok(rows) => rows,
        Err(e) => {
            error = Some(format!("the schedule state could not be read: {e}"));
            Vec::new()
        }
    };
    let stored = match jeeves_state::ScheduleJobs::new(pool.clone()).list().await {
        Ok(rows) => rows,
        Err(e) => {
            error = Some(format!("the stored jobs could not be read: {e}"));
            Vec::new()
        }
    };
    let now = chrono::Local::now().naive_local();
    let mut jobs: Vec<ScheduleJob> = Vec::new();
    let mut push = |name: String,
                    cron: String,
                    prompt: String,
                    delivery: String,
                    catch_up: bool,
                    skill: Option<String>,
                    run_at: Option<String>| {
        let row = state.iter().find(|row| row.name == name);
        let (next_run, next_run_note) = match run_at.as_deref() {
            Some(at) => (Some(at.to_string()), None),
            None => match jeeves_kernel::schedule::next_run_at(&cron, now) {
                Ok(when) => (Some(when), None),
                Err(why) => (None, Some(why)),
            },
        };
        jobs.push(ScheduleJob {
            source: if skill.is_some() { "skill" } else { "store" }.to_string(),
            skill,
            last_fired_minute: row.and_then(|r| r.last_fired_minute.clone()),
            claimed_minute: row.and_then(|r| r.claimed_minute.clone()),
            next_run,
            next_run_note,
            name,
            cron,
            prompt,
            delivery,
            catch_up,
            run_at,
        });
    };
    for skill in jeeves_memory::skills::loaded_skills(home) {
        let Some(cron) = skill.schedule.clone() else {
            continue;
        };
        push(
            skill.name.clone(),
            cron,
            format!(
                "Run skill '{}' once the way it says: {}",
                skill.name, skill.description
            ),
            "outbox".to_string(),
            true,
            Some(skill.name.clone()),
            None,
        );
    }
    for job in stored {
        push(
            job.name,
            job.cron,
            job.prompt,
            job.delivery,
            job.catch_up,
            None,
            job.run_at,
        );
    }
    jobs.sort_by(|left, right| left.name.cmp(&right.name));
    ScheduleListResponse { jobs, error }
}

pub async fn schedule_save(
    pool: &SqlitePool,
    home: &Path,
    p: ScheduleSaveParams,
) -> Result<ScheduleChangeResponse, String> {
    let body = jeeves_kernel::schedule::JobBody {
        name: p.name,
        cron: p.cron,
        prompt: p.prompt,
        delivery: p.delivery.unwrap_or_default(),
        catch_up: p.catch_up,
        run_at: p.run_at,
    };
    jeeves_tools::schedules::save_job(home, pool, &body)
        .await
        .map(|message| ScheduleChangeResponse { message })
}

pub async fn schedule_remove(
    pool: &SqlitePool,
    home: &Path,
    p: ScheduleRemoveParams,
) -> Result<ScheduleChangeResponse, String> {
    jeeves_tools::schedules::remove_job(home, pool, &p.name)
        .await
        .map(|message| ScheduleChangeResponse { message })
}

pub async fn approval_log(approvals: &jeeves_state::Approvals) -> ApprovalLogResponse {
    match approvals.recent(100).await {
        Ok(rows) => ApprovalLogResponse {
            entries: rows
                .into_iter()
                .map(|row| ApprovalLogEntry {
                    turn_id: row.turn_id,
                    request_id: row.request_id,
                    tool: row.tool,
                    args_preview: row.args_preview,
                    reason: row.reason,
                    outcome: row.outcome,
                    actor: row.actor,
                    decided_at: row.decided_at,
                })
                .collect(),
        },
        Err(e) => {
            eprintln!("(jeeves) the approval audit could not be read: {e}");
            ApprovalLogResponse {
                entries: Vec::new(),
            }
        }
    }
}

pub async fn usage_summary(
    usage: &jeeves_state::Usage,
    p: UsageSummaryParams,
) -> UsageSummaryResponse {
    match usage
        .summary_between(p.since.as_deref(), p.until.as_deref())
        .await
    {
        Ok(summary) => UsageSummaryResponse {
            turns: summary.turns,
            input_tokens: summary.input_tokens,
            output_tokens: summary.output_tokens,
            by_model: summary
                .by_model
                .into_iter()
                .map(|row| UsageByModel {
                    provider: row.provider,
                    model: row.model,
                    turns: row.turns,
                    input_tokens: row.input_tokens,
                    output_tokens: row.output_tokens,
                })
                .collect(),
        },
        Err(e) => {
            eprintln!("(jeeves) the usage rollup could not be read: {e}");
            UsageSummaryResponse {
                turns: 0,
                input_tokens: 0,
                output_tokens: 0,
                by_model: Vec::new(),
            }
        }
    }
}
