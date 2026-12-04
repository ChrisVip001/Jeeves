//! Scheduled jobs as tools: the model can create, list and cancel one from a sentence.
//!
//! Jobs live in state.db (`schedule_jobs`), next to the runtime state of each firing. The same
//! functions below serve three doors: these tools, the `schedule/*` methods behind the capability
//! center, and the scheduler itself, so they cannot disagree about what a valid job is.
//!
//! The Runtime owns the clock: any process that runs `app-server` fires due jobs. A job saved here
//! fires only while some Runtime is up, and the answers say so.

use std::path::Path;
use std::sync::Arc;

use jeeves_kernel::schedule::{self as schedule, JobBody};
use jeeves_state::{ScheduleJobRow, ScheduleJobs};
use serde_json::{Value, json};
use sqlx::SqlitePool;

use jeeves_tool_api::{Tool, ToolCtx, require_str};

/// The local wall clock every door validates against.
fn local_now() -> chrono::NaiveDateTime {
    chrono::Local::now().naive_local()
}

/// The next fire, or the sentence saying why there is none.
fn next_label(cron: &str) -> String {
    match schedule::next_run_at(cron, local_now()) {
        Ok(when) => format!("Next run {when}"),
        Err(why) => format!("({why}, so it will not run)"),
    }
}

/// Skill-declared job names: a stored job may not shadow one.
pub fn reserved(home: &Path) -> Vec<String> {
    jeeves_memory::skills::SkillLoader::for_home(home)
        .skills()
        .iter()
        .filter(|skill| skill.schedule.is_some())
        .map(|skill| skill.name.clone())
        .collect()
}

pub struct Declaration {
    pub job: ScheduleJobRow,
    pub source: &'static str,
    pub blocked: Option<String>,
}

pub async fn declarations(home: &Path, pool: &SqlitePool) -> (Vec<Declaration>, Vec<String>) {
    let store = ScheduleJobs::new(pool.clone());
    let mut diagnostics = Vec::new();
    let stored = match store.list().await {
        Ok(rows) => rows,
        Err(e) => {
            return (Vec::new(), vec![format!("Could not read stored jobs: {e}")]);
        }
    };
    let mut entries: Vec<_> = stored
        .into_iter()
        .map(|job| Declaration {
            job,
            source: "store",
            blocked: None,
        })
        .collect();
    let skills = jeeves_memory::skills::SkillLoader::for_home(home);
    for skill in skills.skills() {
        let Some(cron) = skill.schedule.clone() else {
            continue;
        };
        if let Err(e) = schedule::validate_name(&skill.name) {
            diagnostics.push(format!("Scheduled skill '{}': {e}", skill.name));
            continue;
        }
        let prompt = format!(
            "Run ${} once the way it says: {}",
            skill.name, skill.description
        );
        let blocked = (!skills.can_invoke(skill)).then(|| {
            format!(
                "Scheduled skill '{}' requires model invocation and installed dependencies",
                skill.name
            )
        });
        entries.push(Declaration {
            source: "skill",
            blocked,
            job: ScheduleJobRow {
                name: skill.name.clone(),
                cron,
                prompt,
                delivery: "outbox".into(),
                catch_up: true,
                run_at: None,
            },
        });
    }
    entries.sort_by(|a, b| a.job.name.cmp(&b.job.name));
    for group in entries.chunk_by_mut(|a, b| a.job.name == b.job.name) {
        if group.len() > 1 {
            for entry in group {
                entry.blocked = Some(format!(
                    "Two schedules are named '{}'. Rename one before running them.",
                    entry.job.name
                ));
            }
        }
    }
    (entries, diagnostics)
}

/// Validates and stores one job; the answer is a sentence for the panel or the model.
pub async fn save_job(home: &Path, pool: &SqlitePool, body: &JobBody) -> Result<String, String> {
    let job = schedule::validate(body, &reserved(home), local_now())?;
    let run_at = job
        .run_at
        .map(|at| at.format(schedule::RUN_AT_FORMAT).to_string());
    ScheduleJobs::new(pool.clone())
        .save(&ScheduleJobRow {
            name: job.name.clone(),
            cron: job.cron.clone(),
            prompt: job.prompt,
            delivery: job.delivery.clone(),
            catch_up: job.catch_up,
            run_at: run_at.clone(),
        })
        .await
        .map_err(|error| format!("could not save the job: {error}"))?;
    Ok(match run_at {
        Some(when) => format!(
            "saved \"{}\": once at {when}, delivery {}; it is removed after it runs",
            job.name, job.delivery
        ),
        None => format!(
            "saved \"{}\": {}, delivery {}",
            job.name, job.cron, job.delivery
        ),
    })
}

/// Deletes one stored job; a skill-owned name is refused with the way out.
pub async fn remove_job(home: &Path, pool: &SqlitePool, name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Which one should be deleted? The name is empty".to_string());
    }
    match ScheduleJobs::new(pool.clone()).remove(name).await {
        Ok(true) => Ok(format!("deleted \"{name}\"")),
        Ok(false) => {
            schedule::refuse_skill_owned(name, &reserved(home))?;
            Err(format!("there is no stored job \"{name}\""))
        }
        Err(error) => Err(format!("could not delete the job: {error}")),
    }
}

fn body_from(args: &Value) -> JobBody {
    let text = |key: &str| {
        args.get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    JobBody {
        name: text("name"),
        cron: text("cron"),
        prompt: text("prompt"),
        delivery: {
            let delivery = text("delivery");
            if delivery.is_empty() {
                "outbox".to_string()
            } else {
                delivery
            }
        },
        catch_up: args.get("catch_up").and_then(Value::as_bool),
        run_at: args
            .get("run_at")
            .and_then(Value::as_str)
            .map(str::to_string),
    }
}

pub fn schedule_tools() -> Vec<Tool> {
    vec![schedule_job(), list_schedules(), cancel_schedule()]
}

fn schedule_job() -> Tool {
    Tool {
        name: "schedule_job".to_string(),
        description: "Create a scheduled job: when (a five-field cron to repeat, or run_at to run once) and what (one sentence). At that time it runs as a turn and the result goes to <home>/outbox/. The Runtime fires it while it is up. Use cron for \"send me a briefing at eight every day\" and run_at for \"remind me at 3pm tomorrow\"; a run_at job is removed after it runs."
            .to_string(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "name": {"type": "string", "description": "The job name: lowercase letters, digits, hyphens, e.g. morning-news"},
                "cron": {"type": "string", "description": "Five-field cron: minute hour day month weekday, e.g. `0 8 * * 1-5` for 08:00 on weekdays. Leave empty when run_at is set"},
                "run_at": {"type": "string", "description": "Run once at this local time, `YYYY-MM-DD HH:MM` (e.g. 2026-11-25 15:00); work it out from the [Sent …] time on the user's message. Give this or cron, not both"},
                "prompt": {"type": "string", "description": "The sentence sent to Jeeves when it fires"},
                "delivery": {
                    "type": "string",
                    "enum": ["outbox", "notify", "quiet"],
                    "description": "outbox (default, writes a file) / notify (file + notification) / quiet (log only)"
                },
                "catch_up": {"type": "boolean", "description": "Catch up once after a missed run? Default true"}
            },
            "required": ["name", "prompt"]
        }),
        handler: Arc::new(|ctx: ToolCtx, args: Value| {
            Box::pin(async move {
                let body = body_from(&args);
                let summary = save_job(&ctx.home, &ctx.chat.pool(), &body)
                    .await
                    .map_err(|why| anyhow::anyhow!(why))?;
                let next = if body.run_at.as_deref().is_some_and(|at| !at.trim().is_empty()) {
                    String::new()
                } else {
                    let cron = body.cron.split_whitespace().collect::<Vec<_>>().join(" ");
                    format!(" {}.", next_label(&cron))
                };
                Ok(format!(
                    "{summary}.{next}\n\nIt fires while the Runtime is up (the cockpit shows this job under Capabilities → Scheduled jobs)."
                ))
            })
        }),
    }
}

fn list_schedules() -> Tool {
    Tool {
        name: "list_schedules".to_string(),
        description: "List the scheduled jobs (name, cron, prompt, delivery). Use it when the user asks what is scheduled. Last and next run times are in the cockpit."
            .to_string(),
        input_schema: json!({"type": "object", "properties": {}, "required": []}),
        handler: Arc::new(|ctx: ToolCtx, _args: Value| {
            Box::pin(async move {
                let (entries, mut diagnostics) = declarations(&ctx.home, &ctx.chat.pool()).await;
                let mut lines = Vec::new();
                for entry in entries {
                    let job = entry.job;
                    let when = job.run_at.map_or(job.cron, |at| format!("once at {at}"));
                    if let Some(reason) = entry.blocked { diagnostics.push(reason); }
                    lines.push(format!("- {} · {when} · {} ({})", job.name, job.prompt.chars().take(60).collect::<String>(),entry.source));
                }
                let mut out = if lines.is_empty() { "No scheduled jobs yet.".into() } else {
                    format!("{} scheduled jobs:\n{}", lines.len(), lines.join("\n"))
                };
                for reason in diagnostics { out.push_str(&format!("\nNote: {reason}")); }
                Ok(out)
            })
        }),
    }
}

fn cancel_schedule() -> Tool {
    Tool {
        name: "cancel_schedule".to_string(),
        description:
            "Delete a scheduled job (by name; only the stored ones). Use it when the user says \"cancel that job\"; a job that comes with a skill has to be changed in its SKILL.md, and this tool refuses and says so."
                .to_string(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "name": {"type": "string", "description": "The job name (check with list_schedules first)"}
            },
            "required": ["name"]
        }),
        handler: Arc::new(|ctx: ToolCtx, args: Value| {
            Box::pin(async move {
                let name = require_str(&args, "name")?;
                remove_job(&ctx.home, &ctx.chat.pool(), &name)
                    .await
                    .map_err(|why| anyhow::anyhow!(why))
            })
        }),
    }
}
