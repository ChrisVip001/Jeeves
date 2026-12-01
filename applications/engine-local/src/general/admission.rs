//! Bind immutable admission arguments and subsequent executions to the local task.
use super::Binding;
use anyhow::{Context, Result, ensure};
use jeeves_state::{
    NewTask, TaskStatus, Tasks,
    admission::TaskRunAdmission,
    external_waits::{ExternalWaits, NewInputCondition},
    local_task,
};
use serde::Deserialize;
use sqlx::{SqliteConnection, SqlitePool};

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Input {
    source: String,
    event_key: String,
    description: String,
    expires_at: Option<String>,
}

pub(super) struct Assignment<'a> {
    pub pack: Option<(&'a std::path::Path, &'a str)>,
    pub registry: Option<&'a jeeves_tools::ToolRegistry>,
    pub evidence_reads: Option<jeeves_research_pack::evidence_scope::EvidenceReads>,
    pub goal: &'a str,
    pub acceptance: &'a str,
    pub condition: Option<&'a str>,
    pub input: Option<Input>,
    pub max_rounds: i32,
}
pub(super) async fn start(
    pool: &SqlitePool,
    id: &str,
    binding: &Binding,
    assignment: Assignment<'_>,
) -> Result<()> {
    let Assignment {
        goal,
        pack,
        registry,
        evidence_reads,
        acceptance,
        condition,
        input,
        max_rounds,
    } = assignment;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let binding = serde_json::to_string(binding)?;
    let saved = local_task::saved_assignment(&mut tx, id).await?;
    if let Some((original, route, checks, goal_condition)) = saved {
        let prior = local_task::input_condition(&mut tx, id).await?;
        let prior = prior.map(|(source, event_key, description, expires_at)| Input {
            source,
            event_key,
            description,
            expires_at,
        });
        let (stored, proof) = local_task::evidence_grant(&mut tx, id).await?;
        ensure!(
            jeeves_research_pack::evidence_scope::same_grant(
                stored.as_deref(),
                proof.as_deref(),
                evidence_reads.as_ref(),
                pack.map(|(_, id)| id),
                goal
            )? && original == goal
                && route == binding
                && checks == acceptance
                && goal_condition.as_deref() == condition
                && prior == input,
            "This run ID already has another assignment, route or acceptance contract"
        );
        return Ok(());
    }
    local_task::create_session(&mut tx, id).await?;
    Tasks::insert(
        &mut tx,
        NewTask {
            id,
            session_id: Some(id),
            title: goal,
            goal_condition: condition,
            goal_draft: None,
            acceptance_json: acceptance,
            budget_json: "{}",
            cwd: None,
            max_rounds,
            tier: None,
        },
        None,
    )
    .await?;
    if pack.is_some() || evidence_reads.is_some() {
        jeeves_research_pack::evidence_scope::save(
            &mut tx,
            id,
            goal,
            evidence_reads.as_ref(),
            acceptance,
            pack,
            registry.context("Missing evidence registry")?,
        )
        .await?;
    }
    if let Some(input) = input {
        ExternalWaits::define_on(
            &mut tx,
            NewInputCondition {
                condition_id: &format!("{id}:input"),
                task_id: id,
                source: &input.source,
                event_key: &input.event_key,
                description: &input.description,
                expires_at: input.expires_at.as_deref(),
            },
        )
        .await?;
    }
    admit(&mut tx, id, id, goal, &binding).await?;
    tx.commit().await?;
    Ok(())
}

pub(super) async fn rerun(pool: &SqlitePool, task: &str, key: &str) -> Result<()> {
    ensure!(
        !key.trim().is_empty() && key.len() <= 256,
        "Invalid rerun request key"
    );
    let run = format!(
        "general-run:{}",
        jeeves_kernel::workflow::digest(&["rerun", task, key])
    );
    ensure!(run != task, "Run identity collision");
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let existing = local_task::run_owner(&mut tx, &run).await?;
    if let Some(owner) = existing {
        ensure!(owner == task, "Run identity belongs to another task");
        return Ok(());
    }
    let (goal, binding) = local_task::original_assignment(&mut tx, task)
        .await?
        .context("Missing original assignment")?;
    let changed = local_task::reopen_done(&mut tx, task).await?;
    ensure!(changed, "Only a completed task can start another run");
    admit(&mut tx, task, &run, &goal, &binding).await?;
    tx.commit().await?;
    Ok(())
}

async fn admit(
    conn: &mut SqliteConnection,
    task: &str,
    run: &str,
    goal: &str,
    binding: &str,
) -> Result<()> {
    jeeves_runtime::lifecycle::admit_on(
        conn,
        TaskRunAdmission {
            task_id: task,
            session_id: task,
            run_id: run,
            turn_id: run,
            expected_status: TaskStatus::Pending,
            lease_owner: None,
            notify_requested: false,
            notify_target: None,
        },
        goal,
        binding,
    )
    .await?;
    local_task::save_route(conn, run, binding).await?;
    Ok(())
}
